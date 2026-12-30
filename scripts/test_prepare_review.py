"""Exercise the local hand-off with synthetic executable bytes only."""
from hashlib import sha256
import json
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import prepare_review


class ReviewKit(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.exe = self.root / "PRIVATE candidate.exe"
        self.exe.write_bytes(b"test bytes, never run")
        self.out = self.root / "review.zip"
        (self.root / "board.json").write_bytes(b"PRIVATE")
        (self.root / "samples.json").write_bytes(b"PRIVATE")

    def test_resources_are_checked_on_the_packed_bytes_and_files_are_reproducible(self):
        original = self.exe.read_bytes()

        def check_copy(path):
            self.assertNotEqual(path, self.exe)
            self.assertEqual(path.read_bytes(), original)
            self.exe.write_bytes(b"later replacement")

        with patch.object(prepare_review.check_release, "main", side_effect=check_copy) as check:
            prepare_review.prepare(self.exe, self.out)
            check.assert_called_once()
            self.exe.write_bytes(original)
            second = self.root / "another.zip"
            prepare_review.prepare(self.exe, second)
            self.assertEqual(second.read_bytes(), self.out.read_bytes())

        with ZipFile(self.out) as archive:
            self.assertIsNone(archive.testzip())
            names = archive.namelist()
            self.assertEqual(len(names), len(set(names)))
            self.assertTrue(all(n.startswith("SmoothDeck-review/") and ".." not in n for n in names))
            self.assertFalse(any(n.endswith(("board.json", "samples.json", ".log", ".pyc")) for n in names))
            self.assertEqual(archive.read("SmoothDeck-review/target/release/smoothdeck.exe"), original)
            expected = {}
            for line in archive.read("SmoothDeck-review/SHA256SUMS").decode().splitlines():
                digest, name = line.split("  ")
                self.assertNotIn(name, expected)
                expected[name] = digest
            actual = {name.removeprefix("SmoothDeck-review/"): sha256(archive.read(name)).hexdigest()
                      for name in names if name != "SmoothDeck-review/SHA256SUMS"}
            self.assertEqual(actual, expected)
            archive.extractall(self.root)
        kit = self.root / "SmoothDeck-review"
        links = re.findall(r"\]\(([^)]+)\)", (kit / "README.md").read_text(encoding="utf8"))
        self.assertTrue(links)
        for link in links:
            self.assertTrue((kit / link).is_file(), link)
        plan = subprocess.check_output([sys.executable, "-B", "scripts/queue_tasks.py",
                                        "review-plan", "--json"], cwd=kit)
        self.assertIn("groups", json.loads(plan))
        result = subprocess.run([sys.executable, "-B", "scripts/review_evidence.py",
                                 "target/release/smoothdeck.exe", "missing"],
                                cwd=kit, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(json.loads(result.stdout)["incomplete"]), 5)
        self.assertFalse((kit / "missing").exists())

    def test_failed_resource_validation_and_existing_destinations_do_not_write(self):
        with patch.object(prepare_review.check_release, "main", side_effect=ValueError("bad PE")):
            with self.assertRaises(ValueError):
                prepare_review.prepare(self.exe, self.out)
        self.assertFalse(self.out.exists())
        self.out.write_bytes(b"user data")
        with patch.object(prepare_review.check_release, "main"):
            with self.assertRaises(FileExistsError):
                prepare_review.prepare(self.exe, self.out)
        self.assertEqual(self.out.read_bytes(), b"user data")

    def build(self, run=None):
        with patch.object(prepare_review.check_release, "main"):
            prepare_review.prepare(self.exe, self.out, run)
        return sha256(self.out.read_bytes()).hexdigest()

    def test_clean_extract_including_all_documentation_and_terminal_tools(self):
        digest = self.build()
        with ZipFile(self.out) as archive:
            archive.extractall(self.root)
        kit = self.root / "SmoothDeck-review"
        for entry in [*kit.rglob("*.md"), kit / "REVIEW.html", kit / "docs/GUIDE.html"]:
            page = entry.read_text(encoding="utf8")
            for link in re.findall(r'\]\(([^)]+)\)|href="([^"]+)"', page):
                target = "".join(link).partition("#")[0]
                if target and not target.startswith("https://"):
                    path = (entry.parent / target).resolve()
                    self.assertTrue(path.is_relative_to(kit.resolve()) and path.exists(), (entry.name, target))
        for name in ("docs/licenses/Dependencies.txt", "docs/licenses/Apache-2.0.txt",
                     "docs/licenses/SmoothDeck-MIT.txt", "docs/licenses/Rust-1.90.0.txt",
                     "packaging/Manage-SmoothDeck.ps1", "scripts/benchmark.ps1", "scripts/test_install.ps1",
                     "docs/performance/SOAK.md", "examples/extensions/today.cards.json",
                     "examples/extensions/check.icon.json", "examples/extensions/harbor.theme.json",
                     "examples/workspaces/development.json", ".agent/tasks.json"):
            self.assertTrue((kit / name).is_file(), name)
        self.assertEqual("local", json.loads((kit/"BUILD.json").read_bytes())["source"])
        self.assertIn("本地构建", (kit/"REVIEW.html").read_text(encoding="utf8"))
        for tool in ("scripts/preflight", "scripts/acceptance", "scripts/review_report", "scripts/release_gate",
                     "scripts/check_cli", "scripts/check_benchmark", "scripts/build_provenance",
                     "tests/windows/recovery", "tests/windows/trial", "tests/windows/session",
                     "tests/windows/display", "tests/windows/shortcut", "tests/windows/evidence",
                     "tests/windows/workspace", "tests/windows/workspace_evidence", "tests/windows/soak",
                     "tests/windows/soak_evidence", "tests/windows/lifecycle", "tests/windows/lifecycle_evidence"):
            with self.subTest(tool=tool):
                proc = subprocess.run([sys.executable, "-B", "-E", tool+".py", "--help"], cwd=kit,
                                      capture_output=True)
                self.assertEqual(proc.returncode, 0, proc.stderr)
        check = subprocess.run([sys.executable, "-B", "-I", "scripts/verify_kit.py", str(self.out),
                                "--sha256", digest, "--directory", "."], cwd=kit, capture_output=True)
        self.assertEqual(check.returncode, 0, check.stderr or check.stdout)
        self.assertTrue(json.loads(check.stdout)["ok"])

    def test_remote_origin_matches_actual_bytes_or_refuses_to_write(self):
        import build_provenance as bp
        from test_provenance import artifact, origin, COMMIT, RUN
        program = self.exe.read_bytes()
        data = artifact(program)
        _, record = bp.verify_archive(data, bp.verify_run(RUN, COMMIT, *origin(data)))
        with patch.object(bp, "fetch", return_value=(program, record, data)), \
             patch.object(bp, "clean_revision", return_value=COMMIT):
            self.exe.write_bytes(b"another program")
            with self.assertRaises(ValueError):
                self.build(RUN)
            self.assertFalse(self.out.exists())
            self.exe.write_bytes(program)
            self.build(RUN)
        with ZipFile(self.out) as archive:
            self.assertEqual(json.loads(archive.read("SmoothDeck-review/BUILD.json")), record)
            self.assertIn(f"CI #{RUN}".encode(), archive.read("SmoothDeck-review/REVIEW.html"))
            archive.extractall(self.root)
        kit = self.root / "SmoothDeck-review"
        subprocess.run([sys.executable, "-B", "-E", "scripts/review_report.py", "target/release/smoothdeck.exe",
                        "--output", "recheck.html"], cwd=kit, check=True)
        self.assertEqual((kit / "recheck.html").read_bytes(), (kit / "REVIEW.html").read_bytes())

    def test_offline_digest_and_tree_detect_missing_extra_changed_or_redirected_files(self):
        from verify_kit import verify_zip
        digest = self.build()
        with self.assertRaises(ValueError):
            verify_zip(self.out, "0"*64)
        with ZipFile(self.out) as archive:
            archive.extractall(self.root)
        kit = self.root / "SmoothDeck-review"
        record = verify_zip(self.out, digest.upper(), kit)
        self.assertEqual(record["sha256"], sha256(self.exe.read_bytes()).hexdigest())
        p = kit / "BUILD.json"
        original = p.read_bytes()
        p.unlink()
        with self.assertRaises(ValueError):
            verify_zip(self.out, digest, kit)
        p.write_bytes(b"wrong")
        with self.assertRaises(ValueError):
            verify_zip(self.out, digest, kit)
        p.write_bytes(original)
        extra = kit / "scripts/enum.py"
        extra.write_text("raise RuntimeError()", encoding="utf8")
        with self.assertRaises(ValueError):
            verify_zip(self.out, digest, kit)
        extra.unlink()
        p.unlink()
        (self.root / "substitute").write_bytes(original)
        try:
            p.symlink_to(self.root / "substitute")
        except (OSError, NotImplementedError):
            return
        with self.assertRaises(ValueError):
            verify_zip(self.out, digest, kit)

    def test_zip_rejects_unsafe_names_ambiguous_members_and_stale_manifest(self):
        from verify_kit import verify_zip
        from distribution import write_zip
        for name in ("../data", "a/../b", "C:/temp", "a\\b", "Sha256Sums", "a/COM1.log", "a.",
                     "a/secret:stream", "/extra"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                write_zip(self.out, "Demo", {name: b"test"})
        self.build()
        with ZipFile(self.out) as archive:
            files = {name: archive.read(name) for name in archive.namelist()}
        for bad, data in (("SmoothDeck-review/README.md", b"wrong"),
                          ("SmoothDeck-review/../extra", b"ignored"),
                          ("SmoothDeck-review/a:ads", b"stream"),
                          ("SmoothDeck-review/readme.MD", b"collision")):
            altered = self.root / "changed.zip"
            with ZipFile(altered, "w") as archive:
                for name, body in dict(files, **{bad:data}).items():
                    archive.writestr(name, body)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify_zip(altered, sha256(altered.read_bytes()).hexdigest())
