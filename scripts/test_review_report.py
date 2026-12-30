"""The offline review hand-off must preserve task status and escape project text."""
import copy
from html.parser import HTMLParser
import json
from pathlib import Path
import unittest

import acceptance
import review_report as rr


class Inventory(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids, self.links, self.scripts = [], [], 0

    def handle_starttag(self, tag, attrs):
        data = dict(attrs)
        if "id" in data:
            self.ids.append(data["id"])
        if tag == "a":
            self.links.append(data["href"])
        if tag == "script":
            self.scripts += 1


class Handoff(unittest.TestCase):
    def setUp(self):
        self.tasks = json.loads(Path(".agent/tasks.json").read_bytes())

    def test_every_item_has_a_real_review_area_and_unchanged_dependencies(self):
        before = copy.deepcopy(self.tasks)
        result = rr.describe(self.tasks)
        self.assertEqual(before, self.tasks)
        self.assertEqual(len(result["tasks"]), len(self.tasks))
        self.assertEqual(sum(result["counts"].values()), len(self.tasks))
        for row, task in zip(result["tasks"], self.tasks):
            self.assertEqual(row["status"], task["status"])
            self.assertEqual(row["depends"], task["depends"])
            self.assertTrue(row["checks"])
            self.assertTrue(set(row["checks"]) <= (set(acceptance.FILES) | set(acceptance.MANUAL) | {"ci"}))
            if row["reviewable"]:
                self.assertEqual(row["status"], "review")
                self.assertFalse(row["waiting"])
        self.assertEqual(rr.describe(self.tasks)["queue"]["auto"], result["queue"]["auto"])

    def test_no_text_is_executable_and_technical_checks_have_no_auto_approval(self):
        self.tasks[1]["accept"] = '<script>alert("hello")</script> %%TASKS%%'
        result = rr.describe(self.tasks)
        data = rr.render(result, "1"*64, "1.0.0-rc.1")
        inventory = Inventory()
        inventory.feed(data)
        self.assertEqual(len(set(inventory.ids)), len(inventory.ids))
        self.assertEqual(inventory.scripts, 1)
        self.assertIn("&lt;script&gt;", data)
        self.assertNotIn("<script>alert", data)
        self.assertTrue(all(link.startswith("#") or link.startswith(("docs/", "tests/", "CHANGELOG"))
                            for link in inventory.links))
        for task in self.tasks:
            self.assertIn(task["id"], inventory.ids)
        self.assertEqual(rr.describe(self.tasks)["counts"], result["counts"])
        self.assertIn("待采集", data)
        self.assertNotIn("已批准发布", data)

    def test_unknown_work_is_still_reviewable_through_ci(self):
        new = dict(self.tasks[0], id="OTHER-899", status="ready", depends=[])
        self.assertEqual(rr.describe([new])["tasks"][0]["checks"], ["ci"])
