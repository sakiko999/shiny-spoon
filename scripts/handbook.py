"""Compile the project's local Markdown conventions into one script-free Windows review guide."""
from html import escape
import posixpath
import re

from distribution import COMMON, source

CHAPTERS = {
    "docs/VM_REVIEW.md": ("start", "首次试用"),
    "docs/ACCEPTANCE.md": ("acceptance", "收集验收记录"),
    "CHANGELOG.md": ("changes", "迁移与变更"),
    "tests/windows/README.md": ("desktop", "桌面与异常恢复"),
    "tests/windows/overview.md": ("overview", "页面总览"),
    "tests/windows/appearance.md": ("appearance", "外观与无障碍"),
    "docs/WORKSPACES.md": ("workspace", "工作空间"),
    "docs/EXTENSIONS.md": ("extensions", "主题与卡片"),
    "tests/windows/cards.md": ("cards", "卡片交互"),
    "docs/performance/README.md": ("performance", "性能基线"),
    "docs/performance/SOAK.md": ("soak", "24 小时观测"),
    "docs/INSTALLATION.md": ("install", "安装与回滚"),
    "tests/windows/lifecycle.md": ("lifecycle", "签名升级验收"),
    "docs/RELEASE.md": ("release", "发布条件"),
}
DESKTOP = {"接管和异常恢复": "recovery", "Explorer 重启和会话切换": "session",
           "无托盘退出": "shortcut", "混合 DPI 显示器热拔插": "display"}
TOKEN = re.compile(r"`([^`\n]+)`|\*\*([^*\n]+)\*\*|\[([^]\n]+)\]\(([^)\n]+)\)")


def link(path, target):
    file = posixpath.normpath(posixpath.join(posixpath.dirname(path), target))
    if file in CHAPTERS:
        return "#" + CHAPTERS[file][0]
    if file in COMMON and file.startswith("examples/"):
        return "../" + file
    raise ValueError(f"unexpected link in {path}")


def inline(path, text):
    pieces, end = [], 0
    for match in TOKEN.finditer(text):
        pieces.append(escape(text[end:match.start()]))
        code, emphasis, label, dest = match.groups()
        if code:
            pieces.append(f"<code>{escape(code)}</code>")
        elif emphasis:
            pieces.append(f"<strong>{escape(emphasis)}</strong>")
        else:
            pieces.append(f'<a href="{link(path, dest)}">{escape(label)}</a>')
        end = match.end()
    return "".join(pieces) + escape(text[end:])


def table(path, rows):
    columns = [row.strip("|").split("|") for row in rows]
    if (len(columns) < 2 or any(len(row) != len(columns[0]) for row in columns)
            or not all(re.fullmatch(r":?-+:?", x.strip()) for x in columns[1])):
        raise ValueError(f"invalid guide table in {path}")
    result = ['<div class="table" tabindex="0"><table>']
    for i, row in enumerate(columns):
        if i != 1:
            tag = "th" if i == 0 else "td"
            result.append("<tr>" + "".join(f"<{tag}>{inline(path, x.strip())}</{tag}>" for x in row) + "</tr>")
    return "".join(result) + "</table></div>"


def chapter(path, slug, raw, number):
    rows = raw.decode("utf8").splitlines()
    if not rows or not rows[0].startswith("# "):
        raise ValueError(f"expected guide heading in {path}")
    parts = [f'<article id="{slug}"><span class="number">SECTION　{number:02d}</span>',
             f'<h2>{inline(path, rows[0][2:])}</h2>']
    out, sections, i = [], [], 1
    while i < len(rows):
        row = rows[i]
        i += 1
        if row.startswith("```"):
            start = i
            try:
                i = rows.index("```", start)
            except ValueError:
                raise ValueError(f"unclosed command block in {path}") from None
            body = "\n".join(rows[start:i]) + "\n"
            out.append(f'<pre tabindex="0"><code>{escape(body)}</code></pre>')
            i += 1
        elif row.startswith("## "):
            title = row[3:]
            key = f"{slug}-{len(sections)+1}"
            if slug == "desktop":
                key = DESKTOP.get(title, key)
            sections.append(f'<a href="#{key}">{escape(title)}</a>')
            out.append(f'<h3 id="{key}">{inline(path, title)}</h3>')
        elif row.startswith("|"):
            start = i-1
            while i < len(rows) and rows[i].startswith("|"):
                i += 1
            out.append(table(path, rows[start:i]))
        elif match := re.match(r"(-|\d+\.) ", row):
            style, prefix = ("ul", r"- ") if match[1] == "-" else ("ol", r"\d+\. ")
            out.append(f"<{style}>")
            while True:
                out.append("<li>" + inline(path, row[match.end():]) + "</li>")
                if i == len(rows) or not (match := re.match(prefix, rows[i])):
                    break
                row = rows[i]
                i += 1
            out.append(f"</{style}>")
        elif row.strip():
            out.append(f'<p>{inline(path, row)}</p>')
    if sections:
        parts.append('<div class="jump">' + "".join(sections) + "</div>")
    original = posixpath.relpath(path, "docs")
    parts += out + [f'<footer><a href="{original}">原始 Markdown</a>',
                    '<a href="#contents">返回目录 ↑</a></footer></article>']
    return "\n".join(parts)


def render(files, version):
    nav, content = [], []
    for i, (path, (slug, title)) in enumerate(CHAPTERS.items(), 1):
        nav.append(f'<a href="#{slug}"><span>{i:02d}</span>{title}</a>')
        content.append(chapter(path, slug, files[path], i))
    values = dict(NAV="\n".join(nav), CONTENT="\n".join(content), VERSION=escape(version))
    template = source("scripts/handbook.html").decode("utf8")
    return re.sub(r"%%([A-Z]+)%%", lambda m: values[m[1]], template)
