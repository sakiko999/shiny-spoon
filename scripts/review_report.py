"""Build a static Chinese hand-off from the task queue and optionally a local acceptance session."""
import argparse
from collections import Counter
from html import escape
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import acceptance as ac
from check_release import project_version
import queue_tasks

GROUPS = {"recovery": "接管与恢复", "session": "锁屏与重启", "display": "显示器热拔插",
          "shortcut": "紧急退出", "performance": "性能基线", "workspace": "窗口位置",
          "soak": "24 小时观测", "lifecycle": "签名升级"}
LABEL = {"review": "待验收", "ready": "待开发", "blocked": "受阻", "done": "已完成"}
TOPICS = {"M0": "工程基础", "0.4": "可信桌面", "0.5": "日常交互", "0.6": "工作空间",
          "0.7-0.9": "声明式扩展", "1.0": "正式交付"}
GUIDES = {"workspace": "docs/WORKSPACES.md", "performance": "docs/performance/README.md",
          "soak": "docs/performance/SOAK.md", "lifecycle": "tests/windows/lifecycle.md"}
# Areas identify evidence to review, never approvals. All changes still need CI.
AREA = {
    "SHELL": "recovery session shortcut desktop", "STORAGE": "recovery storage",
    "DIAG": "recovery storage", "DISPLAY": "display", "MENU": "taskbar input",
    "CATALOG": "layout input", "LAYOUT": "layout display", "SEARCH": "input",
    "TEXT": "accessibility", "TASKBAR": "taskbar", "TARGET": "taskbar layout",
    "INPUT": "input", "PERF": "performance soak graphics", "ARCH": "layout input",
    "ASSET": "graphics storage", "EDIT": "layout storage", "ICON": "taskbar graphics",
    "DRAWER": "input accessibility", "UX": "layout input", "DESIGN": "accessibility extensions",
    "SPACE": "workspace workspaces", "EXT": "extensions", "RELEASE": "lifecycle installation",
    "EVIDENCE": "recovery session shortcut display", "UX-005": "display layout",
    "UX-011": "display layout", "QA-002": "recovery desktop", "QA-023": "extensions",
    "RELEASE-001": "soak lifecycle stability installation desktop",
    "RELEASE-004": "soak stability", "RELEASE-005": "lifecycle soak stability",
    "RELEASE-008": "", "RELEASE-009": "", "RELEASE-010": "", "RELEASE-011": "",
}


def describe(tasks):
    queue_tasks.validate(tasks)
    state = queue_tasks.queue_report(tasks)
    batches = queue_tasks.review_plan(tasks)
    priority = {t["id"]: i for i, wave in enumerate(batches["groups"], 1) for t in wave}
    done = {t["id"] for t in tasks if t["status"] == "done"}
    result = []
    for t in tasks:
        key = t["id"]
        refs = AREA.get(key, AREA.get(key.partition("-")[0], "")).split()
        result.append(dict(t, waiting=[d for d in t["depends"] if d not in done],
                           batch=priority.get(key), reviewable=key in state["reviewable"],
                           checks=["ci", *refs]))
    counts = Counter(t["status"] for t in tasks)
    return dict(schema=1, queue=state, counts={k: counts[k] for k in LABEL}, tasks=result)


def tags(values):
    return " ".join(f'<a href="#{key}">{key}</a>' for key in values) or "无"


def task_html(row):
    status = row["status"]
    key = row["id"]
    checks = ["双平台构建" if k == "ci" else GROUPS.get(k, ac.MANUAL.get(k, k))
              for k in row["checks"]]
    if row["reviewable"]:
        origin = "当前可复核"
    elif row["waiting"]:
        origin = "等待 " + tags(row["waiting"])
    elif row["batch"]:
        origin = f'第 {row["batch"]} 批'
    else:
        origin = LABEL[status]
    return f'''<details class="task" id="{key}" data-stage="{row["milestone"]}"
        data-status="{status}" data-first="{int(row["reviewable"])}">
      <summary><span class="ref">{key}</span>
        <span class="goal">{escape(row["accept"])}</span>
        <span class="risk">{row["risk"]}</span>
        <span class="badge {status}">{LABEL[status]}</span>
      </summary>
      <div class="notes"><dl>
        <dt>验收进度</dt><dd>{origin}</dd>
        <dt>前置任务</dt><dd>{tags(row["depends"])}</dd>
        <dt>核对范围</dt><dd>{escape(" · ".join(checks))}</dd>
        <dt>开发记录</dt><dd>{escape(row.get("evidence", "等待提交证据"))}</dd>
        <dt>代码范围</dt><dd class="files">{escape(", ".join(row["scope"]))}</dd>
      </dl></div></details>'''


def render(report, digest, version, *, results=None, provenance=None, handbook=False):
    counts = report["counts"]
    tasks = report["tasks"]
    queue = report["queue"]
    width = len(tasks)
    complete = counts["done"]
    status = results or {}
    captured = status.get("groups", {})
    valid = sum(bool(captured.get(k, {}).get("ok")) for k in GROUPS)
    record = captured.get("manual", {})
    pending = set(record.get("pending", ac.MANUAL))
    failed = set(record.get("failed", []))
    reviewed = len(ac.MANUAL)-len(pending)-len(failed)
    stage = queue["stage"] or "—"
    source = "本地构建"
    if provenance and provenance.get("runId") and provenance.get("revision"):
        source = f'CI #{int(provenance["runId"])} · {escape(provenance["revision"][:10])}'
    machine = []
    for key, name in GROUPS.items():
        info = captured.get(key)
        state = "待采集" if not info else ("通过" if info["ok"] else "待核对")
        guide = f"docs/GUIDE.html#{key}" if handbook else GUIDES.get(key, "tests/windows/README.md")
        badge = "ok" if state == "通过" else ""
        machine.append(f'<a class="check {badge}" href="{guide}"><span>{name}</span><small>{state}</small></a>')
    items = []
    for key, title in ac.MANUAL.items():
        label = "未通过" if key in failed else ("待记录" if key in pending else "已记录")
        items.append(f'<li><code>{key}</code><span>{title}</span><small>{label}</small></li>')
    stages = []
    options = []
    for s in queue_tasks.STAGES:
        entries = [row for row in tasks if row["milestone"] == s]
        if not entries:
            continue
        name = f"{s}　{TOPICS.get(s, '')}"
        options.append(f'<option value="{s}">{name}</option>')
        count = sum(t["status"] == "done" for t in entries)
        stages.append(f'<section class="stage"><h3>{name}<small>已完成 {count} / {len(entries)}</small></h3>'
                      + "".join(task_html(row) for row in entries) + "</section>")
    blocked = [r["id"] for r in tasks if r["status"] == "blocked"]
    values = {
        "BLOCKED": ("查看阻塞项 " + tags(blocked)) if blocked else "当前没有阻塞项。",
        "VERSION": escape(version), "SHA": escape(digest), "SOURCE": source,
        "STAGE": f'{stage} {TOPICS.get(stage, "")}', "TOTAL": str(width), "CLOSED": str(complete),
        "BAR": "".join(f'<i class="{k}" style="flex:{v}"></i>' for k, v in counts.items() if v),
        "LEGEND": "".join(f'<span><i class="{k}"></i>{LABEL[k]} <b>{v}</b></span>' for k, v in counts.items()),
        "FILTERS": "".join(f'<option value="{k}">{label}</option>' for k, label in LABEL.items()),
        "BATCH": str(len(queue["reviewable"])), "AUTOMATIC": queue["auto"] or "暂无",
        "TASKS": "".join(stages), "OPTIONS": "".join(options), "MANUAL": "".join(items),
        "PROOFS": "".join(machine), "VALID": f"{valid} / {len(GROUPS)}",
        "RECORDED": f"{reviewed} / {len(ac.MANUAL)}",
        "REPORT": "离线快照" if results is None else ("复核记录齐全" if status.get("ok") else "复核记录不全"),
    }
    template = (ROOT / "scripts/review.html").read_text(encoding="utf8")
    if handbook:
        sections = {"docs/ACCEPTANCE.md": "acceptance", "docs/RELEASE.md": "release",
                    "tests/windows/README.md": "desktop", "CHANGELOG.md": "changes"}
        for path, section in sections.items():
            template = template.replace(f'href="{path}"', f'href="docs/GUIDE.html#{section}"')
        template = template.replace('class="links">', 'class="links"><a href="docs/GUIDE.html#start">首次试用 ↗</a>')
    return re.sub(r"%%([A-Z]+)%%", lambda m: values[m[1]], template)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--session", type=Path, help="optional session to inspect, read-only")
    parser.add_argument("--output", type=Path, help="new HTML next to the docs folder, otherwise emit JSON")
    args = parser.parse_args()
    report = describe(
        json.loads(ac.regular(ROOT / ".agent/tasks.json", 2 << 20), object_pairs_hook=ac.unique_fields))
    digest = ac.fingerprint(args.exe)
    status = ac.audit(args.exe, args.session) if args.session else None
    if args.output:
        version = project_version()
        origin = None
        if (ROOT / "BUILD.json").exists():
            from build_provenance import validate
            record = ac.read_json(ROOT / "BUILD.json", 8192)
            if record.get("source") == "github-actions" and record.get("sha256") == digest:
                validate(record, digest, version)
                origin = record
        html = render(report, digest, version, results=status, provenance=origin,
                      handbook=(ROOT / "docs/GUIDE.html").is_file())
        ac.write_new(args.output, html.encode("utf8"))
    else:
        print(json.dumps(dict(report, executableSha256=digest, acceptance=status), indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
