from contextlib import chdir
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import train


def asset_fixture(directory, filename):
    data = filename.encode()
    digest = hashlib.sha256(data).hexdigest()
    (directory / filename).write_bytes(data)
    (directory / (filename + ".sha256")).write_text(f"{digest}  {filename}\n")
    return [
        {"name": filename, "digest": "sha256:" + digest},
        {"name": filename + ".sha256"},
    ]


class PackageAssets(unittest.TestCase):
    def setUp(self):
        self.temporary = TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.directory = Path(self.temporary.name)
        self.compiler = train.asset("vita")
        self.assets = asset_fixture(self.directory, self.compiler)

    def test_release_info_pins_optional_formatter_and_requires_complete_pair(self):
        with patch("train.api") as api:
            api.return_value = {"draft": False, "assets": self.assets}
            legacy = train.release_info("vita", "beta", "source", "stable")
            self.assertNotIn("formatter_digest", legacy)
            formatter = asset_fixture(self.directory, train.FORMATTER)
            api.return_value["assets"] += formatter
            actual = train.release_info("vita", "beta", "source", "stable")
            self.assertEqual(actual["formatter_digest"], formatter[0]["digest"])
            for incomplete in (formatter[:1], formatter[1:]):
                api.return_value["assets"] = self.assets[:2] + incomplete
                with self.assertRaisesRegex(RuntimeError, "Incomplete release"):
                    train.release_info("vita", "beta", "source", "stable")

    def test_download_and_publish_preserve_approved_formatter(self):
        self.assets += asset_fixture(self.directory, train.FORMATTER)
        with patch("train.api", return_value={"draft": False, "assets": self.assets}):
            item = train.release_info("vita", "beta", "source", "stable")
        with patch("train.run") as run:
            train.download("vita", item, self.directory)
            self.assertIn(train.FORMATTER, run.call_args.args)
            self.assertIn(train.FORMATTER + ".sha256", run.call_args.args)
        with patch("train.run", return_value="[]") as run, \
                patch("train.published", return_value=False), \
                patch("train.refs", return_value={"refs/tags/stable": "source"}), \
                patch("train.blocked", return_value=False):
            train.publish("vita", "stable", "source", self.directory, prerelease=False)
            upload = next(args.args for args in run.call_args_list if args.args[:3] == ("gh", "release", "upload"))
            self.assertIn(str(self.directory / train.FORMATTER), upload)
            self.assertIn(str(self.directory / (train.FORMATTER + ".sha256")), upload)
        (self.directory / train.FORMATTER).write_bytes(b"damaged")
        with patch("train.run"), self.assertRaisesRegex(ValueError, "Digest mismatch"):
            train.download("vita", item, self.directory)
        with self.assertRaisesRegex(ValueError, "Digest mismatch"):
            train.package_assets("vita", self.directory)

    def test_legacy_package_and_incomplete_companion(self):
        self.assertEqual(len(train.package_assets("vita", self.directory)), 2)
        (self.directory / train.FORMATTER).write_bytes(b"formatter")
        with self.assertRaisesRegex(ValueError, "Incomplete formatter"):
            train.package_assets("vita", self.directory)

    def test_stamp_keeps_formatter_version_in_sync(self):
        with chdir(self.directory), patch("train.run"):
            Path("Cargo.toml").write_text('[package]\nversion = "0.0.2"\n')
            Path("selfhost/src").mkdir(parents=True)
            Path("selfhost/venus.toml").write_text('[project]\nversion = "0.0.2"\n')
            main = Path("selfhost/src/main.vita")
            main.write_text('io::writeln("vitafmt 0.0.2");')
            stage1 = Path("selfhost/src/compiler_main.vita")
            stage1.write_text('io::writeln("vitac-stage1 0.0.2");')
            Path("selfhost/core").mkdir(parents=True)
            stage2 = Path("selfhost/core/main.vita")
            stage2.write_text('io::writeln("vitac-stage2 0.0.2");')
            train.stamp("vita", "0.0.3")
            self.assertEqual(train.version("vita"), "0.0.3")
            self.assertIn('version = "0.0.3"', Path("selfhost/venus.toml").read_text())
            self.assertIn('"vitafmt 0.0.3"', main.read_text())
            self.assertIn('"vitac-stage1 0.0.3"', stage1.read_text())
            self.assertIn('"vitac-stage2 0.0.3"', stage2.read_text())
            main.write_text('io::writeln("vitafmt 0.0.2");')
            train.stamp("vita", "0.0.3")
            self.assertIn('"vitafmt 0.0.3"', main.read_text())

    def test_promote_stage1_and_registry(self):
        for name, key, filename in (("vita", "stage1", train.STAGE1),
                                    ("vita", "stage2", train.STAGE2),
                                    ("venus", "registry", train.REGISTRY)):
            with self.subTest(name=name), TemporaryDirectory() as directory:
                directory = Path(directory)
                assets = asset_fixture(directory, train.asset(name))
                companion = asset_fixture(directory, filename)
                with patch("train.api", return_value={"draft": False, "assets": assets + companion}):
                    item = train.release_info(name, "beta", "source", "stable")
                self.assertEqual(item[key + "_digest"], companion[0]["digest"])
                with patch("train.run") as run:
                    train.download(name, item, directory)
                    self.assertIn(filename, run.call_args.args)
                self.assertIn(str(directory / filename), train.package_assets(name, directory))
                (directory / (filename + ".sha256")).unlink()
                with self.assertRaisesRegex(ValueError, "Incomplete"):
                    train.package_assets(name, directory)
