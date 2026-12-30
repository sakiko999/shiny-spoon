"""Collect only validated logs for one specific candidate, keeping VM profiles out of the evidence set."""
import argparse
from datetime import datetime, timedelta
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import secrets
import stat
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "tests" / "windows")]
import check_benchmark
from check_release import project_version
from evidence import (SUITES, InvalidEvidence, audit_records, reject_constant, require,
                      same_record, unique_fields)
from lifecycle_evidence import review_lifecycle
from recovery import fingerprint
from soak_evidence import integer, read_lines, review_soak
from workspace_evidence import review_workspace

MANUAL = {
    "storage": "旧布局迁移、备份、损坏和文件占用",
    "desktop": "桌面接管、Explorer 异常恢复和托盘退出",
    "layout": "布局、批量导入、拖放预览与撤销重做",
    "input": "拼音搜索、输入法、键盘焦点和 F3 总览",
    "display": "缩放、断屏和布局恢复",
    "taskbar": "菜单、溢出、固定项、时钟和全屏切换",
    "graphics": "背景导入、播放错误、休眠和功耗",
    "accessibility": "高对比度、减少动画、字号和讲述人",
    "workspaces": "窗口切换、位置冲突和用户调整保护",
    "extensions": "卡片和主题的安装、交互、导出与移除",
    "installation": "升级退回、开机启动项归属和卸载恢复",
    "stability": "24 小时原始曲线、GPU 与异常日志复核",
}
FILES = {group: tuple(f"{case}/observations.jsonl" for case in cases) for group, cases in SUITES.items()}
FILES.update(performance=("samples.json",), workspace=("workspace.json",),
             soak=("samples.jsonl", "quit/observations.jsonl"),
             lifecycle=("steps.jsonl", "trial/observations.jsonl"))
ERRORS = (OSError, ValueError, KeyError, IndexError, AttributeError, TypeError,
          RecursionError, OverflowError, StopIteration)


def now_ms():
    return time.time_ns() // 1_000_000


def from_iso(value):
    stamp = datetime.fromisoformat(value)
    require(stamp.utcoffset() == timedelta(0), "missing UTC timestamp")
    return int(stamp.timestamp()*1000)


def windows_long_path(path):
    """Expand an existing DOS short path without resolving symlinks or junctions."""
    import ctypes
    expand = ctypes.WinDLL("kernel32", use_last_error=True).GetLongPathNameW
    expand.argtypes = (ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32)
    expand.restype = ctypes.c_uint32
    result = ctypes.create_unicode_buffer(32768)
    length = expand(str(path), result, len(result))
    require(0 < length < len(result), "cannot check Windows path")
    return Path(result.value)


def simple_path(path):
    path = path.absolute()
    require(".." not in path.parts, "nonlocal path")
    # Check lexical components before resolving the deepest existing parent.
    # Windows TEMP commonly contains RUNNER~1 even when no redirection exists.
    existing = None
    for part in reversed((path, *path.parents)):
        try:
            info = part.lstat()
        except FileNotFoundError:
            break
        require(not stat.S_ISLNK(info.st_mode) and not (
            getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT),
            "unexpected symlink or reparse point")
        existing = part
    require(existing is not None, "missing root directory")
    real = existing.resolve(strict=True)
    if real != existing:
        require(os.name == "nt" and real == windows_long_path(existing), "redirected path")
    return real / path.relative_to(existing)


def regular(path, limit=1 << 20):
    path = simple_path(path)
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= limit,
            "missing, redirected or oversized file")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(0 < len(data) <= limit, "unexpected file size")
    return data


def read_json(path, limit=1 << 20):
    doc = json.loads(regular(path, limit).decode("utf-8-sig"), object_pairs_hook=unique_fields,
                     parse_constant=reject_constant)
    require(type(doc) is dict, "expected a JSON object")
    return doc


def write_new(path, data):
    simple_path(path)
    with path.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())


def new_document(path, record):
    data = json.dumps(record, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    write_new(path, data.encode("utf8"))


def initialize(exe, root, publisher=None):
    simple_path(root)
    if publisher is not None:
        require(re.fullmatch("[0-9a-fA-F]{64}", publisher), "invalid publisher digest")
        publisher = publisher.lower()
    plan = dict(schema=1, reviewId=secrets.token_hex(16), version=project_version(), sha256=fingerprint(exe),
                publisherSha256=publisher, openedMs=now_ms())
    root.mkdir(parents=True, exist_ok=False)
    (root / "checks").mkdir()
    (root / "manual").mkdir()
    new_document(root / "acceptance.json", plan)
    return plan


def load_session(exe, root):
    plan = read_json(root / "acceptance.json", 4096)
    require(set(plan) == {"schema", "reviewId", "version", "sha256", "publisherSha256", "openedMs"}
            and same_record(plan["schema"], 1) and re.fullmatch("[0-9a-f]{32}", plan["reviewId"]),
            "invalid review session")
    require(plan["publisherSha256"] is None or re.fullmatch("[0-9a-f]{64}", plan["publisherSha256"]),
            "invalid certificate digest")
    require(plan["sha256"] == fingerprint(exe) and plan["version"] == project_version(),
            "different executable or project version")
    require(integer(plan["openedMs"], 1_640_995_200_000, now_ms()), "invalid opening time")
    return plan


def session_window(plan, first, last):
    require(integer(first, plan["openedMs"]) and integer(last, first, now_ms()+2000),
            "measurement predates this session or is in the future")


def binding(plan, header):
    require(header["runtime"] == "windows11" and header["reviewId"] == plan["reviewId"],
            "different session or non-native sample")


def check_times(plan, source):
    rows, _ = read_lines(source, 64)
    binding(plan, rows[0])
    previous = 0
    for row in rows:
        require(integer(row["utcMs"], previous) and
                abs((row["seconds"]-rows[0]["seconds"])*1000 - row["utcMs"] + rows[0]["utcMs"]) <= 10000,
                "inconsistent desktop test clock")
        previous = row["utcMs"]
    session_window(plan, rows[0]["utcMs"], rows[-1]["utcMs"])
    return {row["phase"]: row["utcMs"] for row in rows}


def check_group(exe, plan, group, folder):
    digest = plan["sha256"]
    if group in SUITES:
        result = audit_records(digest, folder, group)
        require(result["ok"], "incomplete or invalid desktop observations")
        latest = max(check_times(plan, folder / path)["passed"] for path in FILES[group])
        return dict(build=next(iter(result["cases"].values()))["build"], cases=len(result["cases"]),
                    latestMs=latest)
    if group == "performance":
        path = folder / "samples.json"
        result = check_benchmark.audit(exe, path)
        require(result["ok"] and result["candidate"]["defaultProtocol"], "default benchmark missing")
        report = read_json(path)
        binding(plan, report)
        start, end = from_iso(report["capturedUtc"]), from_iso(report["finishedUtc"])
        session_window(plan, start, end)
        require(end-start >= 300_000, "benchmark capture too short")
        return dict(result["candidate"], latestMs=end)
    if group == "workspace":
        path = folder / "workspace.json"
        result = review_workspace(path, digest)
        require(result["ok"], "native workspace and unplug observations required")
        report = read_json(path)
        binding(plan, report)
        session_window(plan, from_iso(report["started"]), from_iso(report["finished"]))
        return dict(result, latestMs=from_iso(report["finished"]))
    if group == "soak":
        result = review_soak(exe, folder)
        require(result["ok"], "24-hour soak missing or inconclusive")
        times = check_times(plan, folder / "quit/observations.jsonl")
        session_window(plan, result["startedMs"], result["lastSampleMs"])
        require(times["isolated"] <= result["startedMs"] and result["lastSampleMs"] <= times["process-exit"],
                "resource samples outside the observed desktop takeover")
        return dict(result, latestMs=times["passed"])
    if group == "lifecycle":
        require(plan["publisherSha256"], "session has no trusted certificate digest")
        result = review_lifecycle(exe, folder, plan["publisherSha256"], plan["version"])
        require(result["ok"], "signed installation observations incomplete")
        trial = check_times(plan, folder / "trial/observations.jsonl")
        session_window(plan, result["startedMs"], result["finishedMs"])
        require(result["upgradedMs"] <= trial["before"] and trial["passed"] <= result["migratedMs"],
                "trial outside the observed migration")
        return dict(result, latestMs=result["finishedMs"])
    raise InvalidEvidence("unknown review group")


def snapshots(group, source):
    return {name: regular(source / name, (8 if name == "samples.jsonl" else 1) << 20)
            for name in FILES[group]}


def tree_hash(files):
    index = "".join(f"{sha256(body).hexdigest()}  {path}\n" for path, body in sorted(files.items()))
    return sha256(index.encode("utf8")).hexdigest()


def measure(exe, plan, group, folder):
    try:
        before = tree_hash(snapshots(group, folder))
        result = check_group(exe, plan, group, folder)
        require(before == tree_hash(snapshots(group, folder)), "records changed during review")
        return dict(result, ok=True, evidenceSha256=before)
    except InvalidEvidence as error:
        return dict(ok=False, reason=str(error))
    except ERRORS:
        return dict(ok=False, reason="missing or malformed measurements")


def collect(exe, root, group, source):
    require(group in FILES, "unknown group")
    plan = load_session(exe, root)
    directory = simple_path(root / "checks")
    dest = directory / group
    require(not os.path.lexists(dest), "this group was already collected")
    try:
        files = snapshots(group, source)
    except ERRORS:
        return dict(ok=False, reason="missing, redirected or oversized measurements")
    with tempfile.TemporaryDirectory(dir=directory, prefix="collect-") as staging:
        stage = Path(staging) / group
        for name, raw in files.items():
            (stage / name).parent.mkdir(parents=True, exist_ok=True)
            write_new(stage / name, raw)
        result = measure(exe, plan, group, stage)
        if result["ok"]:
            require(plan == load_session(exe, root), "session changed")
            require(not os.path.lexists(dest), "collection changed")
            stage.rename(dest)
        return result


def text_field(value, limit):
    return (type(value) is str and value.strip() and len(value) <= limit
            and all(c.isprintable() for c in value))


def check_entry(plan, key, data):
    require(set(data) == {"schema", "item", "reviewId", "sha256", "tester", "build", "observedMs",
                          "passed", "note", "attachmentSha256"} and same_record(data["schema"], 1)
            and data["item"] == key and data["reviewId"] == plan["reviewId"] and
            data["sha256"] == plan["sha256"], "manual result belongs to a different review")
    require(integer(data["build"], 22000, 1_000_000) and type(data["passed"]) is bool
            and text_field(data["tester"], 80) and text_field(data["note"], 2000),
            "expected tester, Windows build, result and observations")
    require(re.fullmatch("[0-9a-f]{64}", data["attachmentSha256"]), "missing attachment digest")
    session_window(plan, data["observedMs"], data["observedMs"])


def record(exe, root, item, verdict, tester, build, note, attachment):
    require(item in MANUAL and verdict in ("pass", "fail"), "unknown manual check or result")
    plan = load_session(exe, root)
    require(simple_path(attachment).is_file() and attachment.stat().st_size > 0,
            "retain an original capture or test log")
    data = dict(schema=1, item=item, reviewId=plan["reviewId"], sha256=plan["sha256"],
                tester=tester, build=build, observedMs=now_ms(), passed=verdict == "pass", note=note,
                attachmentSha256=fingerprint(attachment))
    check_entry(plan, item, data)
    new_document(root / "manual" / (item + ".json"), data)
    return dict(ok=data["passed"], item=item)


def manual_status(plan, root):
    pending, failed, files, builds = [], [], {}, set()
    latest = 0
    for key in MANUAL:
        path = root / "manual" / (key + ".json")
        try:
            raw = regular(path, 16384)
            report = read_json(path, 16384)
            check_entry(plan, key, report)
            require(regular(path, 16384) == raw, "manual record changed")
            builds.add(report["build"])
            latest = max(latest, report["observedMs"])
            files[key] = raw
            if not report["passed"]:
                failed.append(key)
        except ERRORS:
            pending.append(key)
    return dict(ok=not pending and not failed, pending=pending, failed=failed,
                builds=sorted(builds), evidenceSha256=tree_hash(files), latestMs=latest)


def audit(exe, root):
    try:
        plan = load_session(exe, root)
        groups = {group: measure(exe, plan, group, root / "checks" / group) for group in FILES}
        groups["manual"] = manual_status(plan, root)
        missing = [key for key, result in groups.items() if not result["ok"]]
        require(plan == load_session(exe, root), "session changed")
        report = dict(schema=1, ok=not missing, sha256=plan["sha256"], version=plan["version"],
                      groups=groups, incomplete=missing)
        if not missing:
            records = {key: group["evidenceSha256"].encode("ascii") for key, group in groups.items()}
            records["session"] = regular(root / "acceptance.json", 4096)
            report["evidenceSha256"] = tree_hash(records)
            report["latestMs"] = max(group["latestMs"] for group in groups.values())
        return report
    except ERRORS:
        return dict(schema=1, ok=False, reason="invalid or missing session for this executable",
                    incomplete=["session-file", *FILES, "manual"])


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for verb in ("init", "collect", "record", "status"):
        p = commands.add_parser(verb)
        p.add_argument("exe", type=Path)
        p.add_argument("root", type=Path)
        if verb == "init":
            p.add_argument("--publisher-sha256", help="trusted certificate SHA-256 for signed builds")
        if verb == "collect":
            p.add_argument("group", choices=FILES)
            p.add_argument("source", type=Path, help="folder containing only the required test results or their parent")
        if verb == "record":
            p.add_argument("item", choices=MANUAL)
            p.add_argument("--result", choices=["pass", "fail"], required=True)
            p.add_argument("--tester", required=True)
            p.add_argument("--build", type=int, required=True)
            p.add_argument("--note", required=True)
            p.add_argument("--attachment", type=Path, required=True, help="hash only, never copied")
    args = parser.parse_args(argv)
    try:
        if args.command == "init":
            plan = initialize(args.exe, args.root, args.publisher_sha256)
            result = dict(ok=True, session=plan, manualItems=MANUAL)
        elif args.command == "collect":
            result = collect(args.exe, args.root, args.group, args.source)
        elif args.command == "record":
            result = record(args.exe, args.root, args.item, args.result, args.tester,
                            args.build, args.note, args.attachment)
        else:
            result = audit(args.exe, args.root)
    except InvalidEvidence as error:
        result = dict(ok=False, reason=str(error))
    except FileExistsError:
        result = dict(ok=False, reason="destination already exists. Preserving it")
    except ERRORS:
        result = dict(ok=False, reason="cannot open the session, binary or requested file")
    print(json.dumps(result, indent=2, allow_nan=False, ensure_ascii=True))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
