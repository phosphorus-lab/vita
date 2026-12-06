import unittest
from datetime import date
from unittest.mock import patch

import train


def view(cut="2026-12-07", beta="candidate", stable="shipped"):
    return {
        "refs/heads/master": "development",
        "refs/heads/stable": stable,
        "refs/heads/beta": beta,
        "refs/tags/v0.0.2": "shipped",
        "refs/tags/v0.0.3-beta.1": "candidate",
        "refs/tags/train/cut/" + cut: "development",
    }


class Calendar(unittest.TestCase):
    def test_four_week_boundary(self):
        self.assertEqual(train.window(date(2027, 1, 3)), train.EPOCH)
        self.assertEqual(train.window(date(2027, 1, 4)), date(2027, 1, 4))

    def test_postponed_approval_moves_the_next_freeze_for_both_repos(self):
        self.assertEqual(train.next_cut(train.EPOCH, date(2027, 1, 4)), date(2027, 1, 4))
        self.assertEqual(train.next_cut(train.EPOCH, date(2027, 1, 12)), date(2027, 1, 18))

    def test_version_numbers_are_independent(self):
        self.assertEqual(train.bump("v0.0.2", "0.0.2"), "0.0.3")
        self.assertEqual(train.bump("v0.0.2", "0.2.0"), "0.2.0")
        self.assertEqual(train.candidates({"refs/tags/v0.0.3-beta.10": "a", "refs/tags/v0.0.3-beta.2": "b"}, "v0.0.3")[-1][0], 10)

    @patch("train.setup_git")
    @patch("train.run")
    @patch("train.version", return_value="0.0.3")
    @patch("train.today", return_value=date(2026, 12, 14))
    @patch("train.published", return_value=True)
    @patch("train.api")
    @patch("train.emit")
    def test_weekly_retry_and_skips(self, emit, api, published, today, version, run, setup):
        v = view()
        with patch("train.refs", return_value=v):
            train.prepare("vita", "beta")
            emit.assert_not_called()
            v["refs/heads/beta"] = "fixed"
            api.return_value = {"published_at": "2026-12-13T23:01:00Z"}  # Monday in Bangkok
            train.prepare("vita", "beta")
            emit.assert_not_called()
            api.return_value = {"published_at": "2026-12-07T02:00:00Z"}
            train.prepare("vita", "beta")
            emit.assert_called_once_with(tag="v0.0.3-beta.2", sha="fixed")

    @patch("train.today", return_value=date(2027, 1, 4))
    @patch("train.published", return_value=True)
    @patch("train.blocked", return_value=False)
    @patch("train.release_info", side_effect=lambda n, t, s, v: (n, t, s, v))
    def test_select_exact_pair(self, info, blocked, published, today):
        compiler, manager = view(), view(beta="shipped")
        with patch("train.refs", side_effect=lambda n: compiler if n == "vita" else manager):
            plan = train.selection()
            self.assertEqual(plan["vita"], ("vita", "v0.0.3-beta.1", "candidate", "v0.0.3"))
            self.assertEqual(plan["venus"], ("venus", "v0.0.2", "shipped", "v0.0.2"))
            compiler["refs/heads/beta"] = "untested-fix"
            self.assertIsNone(train.selection())
            compiler["refs/heads/beta"] = "candidate"
            blocked.return_value = True
            self.assertIsNone(train.selection())
            blocked.return_value = False
            today.return_value = date(2027, 1, 3)
            self.assertIsNone(train.selection())
            today.return_value = date(2026, 12, 23)
            self.assertIsNone(train.selection())
            self.assertIsNotNone(train.selection(preview=True))

    def test_no_automatic_approval_for_changes(self):
        plan = {"vita": {"source": "v1-beta.1", "tag": "v1"}, "venus": {"source": "v2", "tag": "v2"}}
        with self.assertRaisesRegex(RuntimeError, "require approval"):
            train.record(plan, unchanged=True)
