"""The compiled hand-off preserves commands and never interprets source HTML."""
from html import escape
import json
from pathlib import Path
import re
import unittest

from test_review_report import Inventory
from distribution import source
import handbook as guide
import review_report as report


class Handbook(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = {name: source(name) for name in guide.CHAPTERS}
        cls.page = guide.render(cls.files, "1.0.0-rc.1")

    def test_every_fence_heading_and_cross_reference_survives(self):
        page = Inventory()
        page.feed(self.page)
        self.assertEqual(page.scripts, 0)
        self.assertEqual(len(page.ids), len(set(page.ids)))
        commands = 0
        for name, raw in self.files.items():
            text = raw.decode("utf8").replace("\r\n", "\n")
            for block in re.findall(r"^```[^\n]*\n(.*?)^```", text, re.M | re.S):
                self.assertIn("<code>" + escape(block) + "</code>", self.page)
                commands += 1
            self.assertIn(guide.CHAPTERS[name][0], page.ids)
        self.assertGreaterEqual(commands, 25)
        self.assertIn("不启动", self.page)
        for target in page.links:
            if target.startswith("#"):
                self.assertIn(target[1:], page.ids)
            elif target != "../REVIEW.html":
                self.assertTrue((Path("docs")/target).is_file(), target)

    def test_untrusted_markup_is_escaped_and_nonlocal_links_are_rejected(self):
        body = '<script src="bad"></script> **test** `echo "ok"`'
        self.assertNotIn("<script", guide.inline("docs/VM_REVIEW.md", body))
        for target in ("https://example.org", "file:///tmp/path", "../../../other", "data:text/html,abc",
                       "javascript:alert", "../examples/extensions/other.json"):
            with self.subTest(target=target), self.assertRaises(ValueError):
                guide.inline("docs/VM_REVIEW.md", f"[text]({target})")
        with self.assertRaises(ValueError):
            guide.render(dict(self.files, **{"docs/ACCEPTANCE.md": b"# Bad\n```\nunterminated"}), "v")

    def test_every_dashboard_link_has_a_matching_handbook_section(self):
        queue = report.describe(json.loads(source(".agent/tasks.json")))
        overview = Inventory()
        overview.feed(report.render(queue, "0"*64, "1.0.0-rc.1", handbook=True))
        page = Inventory()
        page.feed(self.page)
        anchors = [href.partition("#")[2] for href in overview.links if href.startswith("docs/GUIDE.html#")]
        self.assertGreaterEqual(len(anchors), 12)
        for anchor in anchors:
            self.assertIn(anchor, page.ids)
        for group in report.GROUPS:
            self.assertIn(group, anchors)
