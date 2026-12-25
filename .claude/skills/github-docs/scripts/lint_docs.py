#!/usr/bin/env python3
"""Gate for complexity-adaptive GitHub Markdown documentation (references/structure.md, references/voice.md).

  python3 -B scripts/lint_docs.py <target> [--profile auto|simple|standard|comprehensive|user-guide] [--ui] [--strict]

Prints `LINT: <n> checks, <f> failed, <w> warnings`, then one FAIL/WARN line per finding as
`FAIL [CODE] file:line: message`. Exit 1 on any FAIL. --strict also fails on warnings (use before a release).
"""
import argparse, os, re, sys
from urllib.parse import unquote

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import mdlib as M  # noqa: E402

SHELL = {"bash", "sh", "shell", "console", "zsh", "powershell", "ps1", "pwsh", "cmd", "bat", "batch", "fish"}
WHERE = re.compile(
    r"(?i)(?:\b(?:in|from|on|via|open|inside|connect\s+over)\s+(?:a|an|the|your)?\s*(?:[\w/`.-]+\s+){0,2}"
    r"(?:terminal|console|powershell|command prompt|shell|bash|zsh|cmd|ssh|server|nas|host|machine|container|folder|directory|repo(?:sitory)?|project)\b"
    r"|\bpaste (?:it |this )?(?:in|into)\b"
    r"|>_)"
)
PAD_FAIL = re.compile(
    r"(?i)\b(don'?t worry|no need to worry|rest assured|needless to say|simply|obviously|of course|feel free to|"
    r"please note|it(?:'s| is) important to note|it(?:'s| is) worth noting|nothing can go wrong|don'?t panic)\b"
)
PAD_WARN = re.compile(r"(?i)\b(just|easy|easily|basically|in order to|very|really|actually|quickly and easily)\b")
NEGATIVE = re.compile(r"(?i)\b(don'?t|do not|never|avoid|unsafe|not recommended|isn'?t safe)\b")
ALTERNATIVE = re.compile(r"(?i)\b(instead|use|keep|choose|set|turn on|turn off|leave|safe|recommended|only|change|add|select)\b")
PLACEHOLDER_ALL = re.compile(r"WRITE:|(?i:lorem ipsum)")
PLACEHOLDER_PROSE = re.compile(r"\b(?:TODO|TBD|FIXME)\b")
BAD_OBJECTIVE = re.compile(r"(?i)^(understand|know|learn about|be aware|appreciate|grasp|get familiar)\b")
CHOICE_HEAD = {"option", "choice", "value", "mode"}
BAD_SOURCE = re.compile(
    r"(?i)(?:^|[/\\_-])(?:clipart|stock-(?:photo|image|template|art|screenshot)|"
    r"fake-(?:screen|ui|screenshot)|ai-generated|generated-mockup)(?:[/\\._-]|$)"
)
BADGE_URL = re.compile(
    r"(?i)(?:img\.shields\.io|shields\.io/badge|badge\.fury\.io|sonarcloud\.io/api/project_badges|"
    r"badge\.svg|/badges?/|actions/workflows/[^/]+/badge\.svg|codecov\.io/gh/.*/badge)"
)
TEXTBOOK_FILES = {"glossary.md", "revisions.md"}
TEXTBOOK_MARKERS = re.compile(
    r"(?im)^(?:#\s+Chapter\s+\d+:|>\s*\*\*What you will learn\*\*|>\s*\*\*Key takeaways\*\*|##\s+(?:\d+\.\d+\s+)?Check your understanding\b|<!--\s*index:start\s*-->)"
)
TIER_MIN_SCREENSHOTS = {"simple": 1, "standard": 3, "comprehensive": 6}


class Lint:
    def __init__(self, target, profile="auto", ui=False, exclude=(), allow_existing=False):
        self.target = os.path.abspath(target)
        self.is_file = os.path.isfile(self.target)
        self.docs = os.path.dirname(self.target) if self.is_file else self.target
        self.profile = M.detect_profile(self.target) if profile == "auto" else profile
        self.ui = ui
        self.exclude = {e.strip("/").lower() for e in exclude if e.strip("/")}
        self.allow_existing = allow_existing
        self.checks, self.fails, self.warns = 0, [], []
        self.figs, self.raster_figs, self.ui_procs = 0, 0, 0
        self.local_raster_paths = set()

    def check(self, ok, code, where, msg, warn=False):
        self.checks += 1
        if not ok:
            (self.warns if warn else self.fails).append("%s [%s] %s: %s" % ("WARN" if warn else "FAIL", code, where, msg))
        return ok

    def run(self):
        if self.is_file:
            name = os.path.basename(self.target)
            self.pages = {name: M.Page(self.target)}
            self.order, self.chapters, self.appx = [name], [], []
            self.page(name, self.pages[name])
            self.textbook_leak()
            self.figures_gate()
            return
        d = self.docs
        if not os.path.isdir(d):
            self.check(False, "STRUCTURE", d, "docs folder not found"); return
        if self.profile == "simple":
            readme = os.path.join(d, "README.md")
            if not self.check(os.path.isfile(readme), "STRUCTURE", d, "README.md not found"):
                return
            self.pages = {"README.md": M.Page(readme)}
            self.order, self.chapters, self.appx = ["README.md"], [], []
            self.page("README.md", self.pages["README.md"])
            self.textbook_leak()
            self.figures_gate()
            return
        if self.profile in ("standard", "comprehensive"):
            order, topics = M.topic_pages(d)
            self.pages = {n: M.Page(os.path.join(d, n)) for n in order}
            self.order, self.chapters, self.appx = order, topics, []
            if self.profile == "comprehensive":
                self.check("README.md" in self.pages, "STRUCTURE", "docs", "README.md hub is missing for comprehensive profile")
                self.check(len(topics) >= 2, "STRUCTURE", "docs", "comprehensive profile needs at least two topic pages")
                titles = {n: self.h1(n) for n in topics}
                self.check(any(re.search(r"(?i)\bsafe|secur", n + " " + t) for n, t in titles.items()), "SECURITY_TOPIC", "docs",
                           "no security topic page (filename or title with 'safe' or 'secure')")
                trouble = any(self.is_trouble_table(h) for p in self.pages.values() for _, h, _r in p.tables())
                self.check(trouble, "TROUBLESHOOTING", "docs", "no troubleshooting table (Problem | Likely cause | Fix)")
                if "README.md" in self.pages:
                    self.hub_home(self.pages["README.md"])
            else:
                self.check(len(topics) >= 1, "STRUCTURE", "docs", "standard profile needs at least one topic *.md page")
            for n in order:
                self.page(n, self.pages[n])
            self.textbook_leak()
            self.check_subdirs(d)
            self.check_root_readme(d)
            self.figures_gate()
            self.sync_state()
            return
        # user-guide (opt-in textbook manual)
        order, chapters, appx = M.guide_pages(d)
        self.pages = {n: M.Page(os.path.join(d, n)) for n in order}
        self.order, self.chapters, self.appx = order, chapters, appx
        self.structure()
        for n in order:
            self.page(n, self.pages[n])
        self.check_subdirs(d)
        self.check_root_readme(d)
        self.figures_gate()
        for n in chapters:
            self.chapter(n, self.pages[n])
        self.answers()
        self.glossary()
        self.sync_state()

    def textbook_leak(self):
        if self.profile == "user-guide":
            return
        for n, p in self.pages.items():
            is_tb_file = n in TEXTBOOK_FILES or bool(re.fullmatch(r"appendix-a-answers\.md", n))
            if is_tb_file and not self.allow_existing:
                has_markers = bool(TEXTBOOK_MARKERS.search(p.text))
                if n == "appendix-a-answers.md" or has_markers:
                    self.check(False, "TEXTBOOK_LEAK", n,
                               "textbook user-guide file %r is only allowed in --profile user-guide" % n)
                else:
                    self.check(False, "TEXTBOOK_LEAK", n,
                               "%r looks like a user-guide file; remove it or pass --allow-existing if the repo already maintains it" % n, warn=True)
            for i, l in p.text_lines():
                if TEXTBOOK_MARKERS.search(l):
                    self.check(False, "TEXTBOOK_LEAK", "%s:%d" % (n, i + 1),
                               "textbook user-guide element %r found in %s profile; use --profile user-guide only when explicitly requested"
                               % (l.strip()[:60], self.profile))

    def check_subdirs(self, d):
        extras = [e for e in M.extra_subdirs_md(d) if e.split("/", 1)[0].lower() not in self.exclude]
        if extras:
            self.check(False, "SUBDIR_UNPROCESSED", "docs",
                       "Markdown file(s) in subdirectories were not processed: %s (use --exclude <dir> to ignore)" % ", ".join(extras[:6]), warn=True)

    def check_root_readme(self, d):
        if os.path.basename(d).lower() != "docs":
            return
        root_readme = os.path.join(os.path.dirname(d), "README.md")
        if not os.path.isfile(root_readme):
            self.check(False, "ROOT_LINKS", os.path.dirname(d),
                       "parent repository has no README.md linking to docs/", warn=True)
            return
        txt = M.read_file(root_readme)
        has_link = bool(re.search(r"(?:\]\(\.?/?docs(?:/|\)|\b)|href=[\"']\.?/?docs(?:/|[\"']))", txt, re.I))
        self.check(has_link, "ROOT_LINKS", root_readme,
                   "root README.md does not link to docs/", warn=True)

    def hub_home(self, p):
        heads = [M.plain(t).lower() for _, lvl, t in p.headings if lvl == 2]
        for need in ("where to find each task", "contents", "prerequisites", "about these docs"):
            self.check(need in heads, "HOME_SECTIONS", "README.md", "missing the '%s' section" % need.capitalize())
        self.check("<!-- contents:start -->" in p.text, "HOME_SECTIONS", "README.md", "Contents has no <!-- contents:start --> marker for sync")
        finder = [t for t in p.tables() if [c.lower() for c in t[1][:2]] == ["if you want to", "go to"]]
        linked = sum(1 for r in finder[0][2] if re.search(r"\]\([\w-]+\.md", " ".join(r))) if finder else 0
        need_links = min(3, len(self.chapters))
        self.check(linked >= need_links, "TASK_FINDER", "README.md",
                   "the 'Where to find each task' table (If you want to | Go to) needs rows linking at least %d topic pages" % need_links)

    # ---------------- guide-wide (user-guide)
    def structure(self):
        names = set(self.order)
        for need in ("README.md", "glossary.md", "revisions.md", "index.md"):
            self.check(need in names, "STRUCTURE", "docs", "%s is missing (references/structure.md)" % need)
        self.check(len(self.chapters) >= 2, "STRUCTURE", "docs", "a guide needs at least two chapters (01-*.md, 02-*.md)")
        nums = [int(c[:2]) for c in self.chapters]
        self.check(nums == list(range(1, len(nums) + 1)), "CHAPTER_FILES", "docs", "chapter files must be numbered 01, 02, ... without gaps (found %s)" % nums)
        titles = {n: self.h1(n) for n in self.chapters}
        self.check(any(re.search(r"(?i)\bsafe|secur", t) for t in titles.values()), "SECURITY_CHAPTER", "docs",
                   "no chapter about keeping the app safe (a chapter title with 'safe' or 'secure')")
        trouble = any(self.is_trouble_table(h) for p in self.pages.values() for _, h, _r in p.tables())
        self.check(trouble, "TROUBLESHOOTING", "docs", "no troubleshooting table (Problem | Likely cause | Fix)")
        self.check(any(re.search(r"(?i)setting", a) for a in self.appx), "SETTINGS_REFERENCE", "docs",
                   "no settings reference appendix (appendix-b-settings-reference.md) listing every field", warn=True)
        ex = any("**Worked example**" in "\n".join(b) for p in self.pages.values() for _, k, b, _ok in p.alerts())
        self.check(ex, "WORKED_EXAMPLE", "docs", "the guide has no worked example (a [!NOTE] alert starting **Worked example**)")
        self.check(any(self.questions(self.pages[c]) for c in self.chapters), "CHECKS", "docs",
                   "no chapter has Check your understanding questions", warn=True)
        if "README.md" in self.pages:
            self.home(self.pages["README.md"])
        if "revisions.md" in self.pages:
            t = [x for x in self.pages["revisions.md"].tables() if [c.lower() for c in x[1][:3]] == ["version", "date", "change"]]
            self.check(bool(t and t[0][2]), "REVISIONS", "revisions.md", "needs a Version | Date | Change table with at least one row")
        if "index.md" in self.pages:
            n = sum(1 for _, l in self.pages["index.md"].text_lines() if l.startswith("- ["))
            self.check(n >= 3, "INDEX", "index.md", "fewer than 3 index entries; add <!-- index: term --> markers under headings and run sync")

    def home(self, p):
        heads = [M.plain(t).lower() for _, lvl, t in p.headings if lvl == 2]
        for need in ("who this guide is for", "how to use this guide", "contents", "what you need", "about this guide"):
            self.check(need in heads, "HOME_SECTIONS", "README.md", "missing the '%s' section" % need.capitalize())
        self.check("<!-- contents:start -->" in p.text, "HOME_SECTIONS", "README.md", "Contents has no <!-- contents:start --> marker for sync")
        finder = [t for t in p.tables() if [c.lower() for c in t[1][:2]] == ["if you want to", "go to"]]
        linked = sum(1 for r in finder[0][2] if re.search(r"\]\(\d{2}-[\w-]+\.md", " ".join(r))) if finder else 0
        self.check(linked >= min(3, len(self.chapters)), "TASK_FINDER", "README.md",
                   "the 'Where to find each task' table (If you want to | Go to) needs rows linking at least %d chapters" % min(3, len(self.chapters)))
        self.check(bool(re.search(r"(?i)\breading paths\b", p.text)), "READING_PATHS", "README.md",
                   "How to use this guide has no **Reading paths.** note for first-time and returning readers", warn=True)

    def _shotlist_info(self):
        candidates = [os.path.join(self.docs, "images", "SHOTLIST.md")]
        if self.profile == "simple":
            candidates = [
                os.path.join(self.docs, "docs", "images", "SHOTLIST.md"),
                os.path.join(self.docs, "assets", "SHOTLIST.md"),
                os.path.join(self.docs, "images", "SHOTLIST.md"),
            ]
        shot_path = next((c for c in candidates if os.path.isfile(c)), None)
        if not shot_path:
            return None, False, False, 0
        label = os.path.relpath(shot_path, self.docs).replace(os.sep, "/")
        sp = M.Page(shot_path)
        for i, l in enumerate(sp.lines):
            if PLACEHOLDER_ALL.search(l) or (i not in sp.code and PLACEHOLDER_PROSE.search(l)):
                self.check(False, "PLACEHOLDER", "%s:%d" % (label, i + 1), "unfinished text: %r" % l.strip()[:70])
        shot_ok = False
        pending_total = 0
        blocked_count = 0
        for _i, head, rows in sp.tables():
            if not rows or any(PLACEHOLDER_ALL.search(" ".join(r)) or PLACEHOLDER_PROSE.search(" ".join(r)) for r in rows):
                continue
            shot_ok = True
            hlow = [M.plain(h).lower() for h in head]
            bcol = next((idx for idx, h in enumerate(hlow) if "blocker" in h or "reason" in h), None)
            scol = next((idx for idx, h in enumerate(hlow) if "status" in h), None)
            for r in rows:
                status = M.plain(r[scol]).strip().lower() if scol is not None and len(r) > scol else "pending"
                if status in ("captured", "done", "complete", "completed"):
                    continue
                pending_total += 1
                if bcol is not None and len(r) > bcol and M.plain(r[bcol]).strip().lower() not in ("", "-", "—", "none", "n/a"):
                    blocked_count += 1
        all_pending_blocked = pending_total > 0 and blocked_count == pending_total
        return label, shot_ok, all_pending_blocked, blocked_count

    def _root_readme_captures(self):
        found = set()
        if os.path.basename(self.docs).lower() != "docs":
            return found
        root_dir = os.path.dirname(self.docs)
        root_readme = os.path.join(root_dir, "README.md")
        if not os.path.isfile(root_readme):
            return found
        rp = M.Page(root_readme)
        for _i, alt, src in rp.images():
            if BADGE_URL.search(src) or "logo" in alt.lower() or "logo" in os.path.basename(src).lower():
                continue
            if re.match(r"^[a-z]+:", src):
                continue
            clean = unquote(src.partition("?")[0].partition("#")[0])
            p = os.path.normpath(os.path.join(root_dir, clean.lstrip("/")))
            if os.path.isfile(p) and "illustration" not in os.path.basename(p).lower():
                if re.search(r"\.(png|webp|jpe?g|gif|svg)$", p, re.I):
                    found.add(p)
        return found

    def figures_gate(self):
        shot_label, shot_ok, all_blocked, blocked_count = self._shotlist_info()
        all_local = self.local_raster_paths | self._root_readme_captures()
        has_any_fig = self.figs > 0 or bool(all_local)
        has_real_capture = self.raster_figs > 0 or bool(all_local)
        ui_active = self.ui or self.ui_procs >= 3
        self.check(not ui_active or has_any_fig or shot_ok, "FIGURE_NONE", "docs",
                   "%d procedures quote UI labels (**bold**) or --ui is set, but there are no figures and no SHOTLIST.md; add real screenshots, source-gated illustrations, or a SHOTLIST.md with blocker reasons" % self.ui_procs)
        if ui_active and not has_any_fig and shot_ok and not all_blocked:
            self.check(False, "FIGURE_NONE", shot_label or "images/SHOTLIST.md",
                       "pending screenshots in %s lack a Blocker reason; capture real screenshots when runnable or document each blocker" % (shot_label or "images/SHOTLIST.md"), warn=True)
        if ui_active and has_any_fig and not has_real_capture and not all_blocked:
            self.check(False, "SCREENSHOT_PREFER", "docs",
                       "UI docs use SVG/illustration figures only and no real captures (.png/.webp/.jpg or non-illustration .svg); capture actual screenshots if runnable, or record the blocker reason for each pending row in SHOTLIST.md", warn=True)
        target_min = TIER_MIN_SCREENSHOTS.get(self.profile)
        covered = len(all_local) + blocked_count
        if target_min and self.ui and covered < target_min:
            self.check(False, "SCREENSHOT_COUNT", "docs",
                       "only %d unique local capture(s) (+ %d blocked row(s)) for %s UI docs (target %d+); capture more screens or record blockers in SHOTLIST.md"
                       % (len(all_local), blocked_count, self.profile, target_min), warn=True)

    def sync_state(self):
        try:
            import docs_tool
            _order, _pages, stale, _s = docs_tool.plan(self.docs, profile=self.profile)
        except Exception as e:
            self.check(False, "SYNC_STALE", "docs", "sync could not run: %s" % e); return
        self.check(not stale, "SYNC_STALE", "docs", "numbering, contents, navigation or index is out of date in %s; run docs_tool.py sync --profile %s" % (", ".join(stale), self.profile))

    def answers(self):
        asked = {self.bare(self.h1(c)): (c, len(self.questions(self.pages[c]))) for c in self.chapters if self.questions(self.pages[c])}
        if not asked:
            return
        a = self.pages.get("appendix-a-answers.md")
        if not self.check(a is not None, "ANSWERS", "docs", "chapters ask questions but appendix-a-answers.md is missing"):
            return
        given = {}
        for i, t, s, e in a.sections(2):
            given[self.bare(t)] = sum(1 for k in range(s, e) if re.match(r"^\d+\.\s", a.lines[k]))
        for title, (c, n) in asked.items():
            self.check(given.get(title) == n, "ANSWERS", "appendix-a-answers.md",
                       "%s asks %d question(s); Appendix A has %s under a heading named '%s'" % (c, n, given.get(title, "none"), title))

    def glossary(self):
        g = self.pages.get("glossary.md")
        if not g:
            return
        terms = [M.plain(t) for _, lvl, t in g.headings if lvl == 2]
        self.check(terms == sorted(terms, key=str.lower), "GLOSSARY_ORDER", "glossary.md", "terms are not in A to Z order")
        self.terms = {t: M.slug(t) for t in terms}
        for n in self.chapters:
            p = self.pages[n]
            nav = p.text.find("<!-- nav:start -->")
            nav_line = p.text.count("\n", 0, nav) if nav >= 0 else len(p.lines)
            body = [(i, l) for i, l in p.text_lines() if not l.lstrip().startswith("#") and i < nav_line]
            def visible(l):
                l = re.sub(r"<!--.*?-->", "", l)
                l = re.sub(r"\*\*[^*]+\*\*", "", l)
                return re.sub(r"\[[^\]]*\]\([^)]*\)", lambda m: m.group(0) if "glossary.md" in m.group(0) else "", l)
            for term, anc in self.terms.items():
                rx = re.compile(r"(?i)\b%s\b" % re.escape(term))
                first = next((i for i, l in body if rx.search(visible(l))), None)
                if first is None:
                    continue
                linked = any("glossary.md#%s" % anc in l for i, l in body if i <= first)
                self.check(linked, "GLOSSARY_LINK", "%s:%d" % (n, first + 1), "first use of '%s' isn't linked to glossary.md#%s" % (term, anc), warn=True)

    # ---------------- per page
    def page(self, n, p):
        h1s = [h for h in p.headings if h[1] == 1]
        self.check(len(h1s) == 1, "H1_ONE", n, "a page has exactly one # heading (found %d)" % len(h1s))
        prev = 1
        for i, lvl, t in p.headings:
            self.check(lvl <= prev + 1, "HEADING_LEVEL", "%s:%d" % (n, i + 1), "heading level jumps from %d to %d" % (prev, lvl))
            prev = lvl
            words = [w for w in re.findall(r"[A-Za-z][A-Za-z'-]*", M.NUM_PREFIX.sub("", M.plain(t)))[1:] if len(w) > 3 and not w.isupper()]
            self.check(not (len(words) >= 3 and all(w[0].isupper() for w in words)), "HEADING_CASE", "%s:%d" % (n, i + 1),
                       "heading looks like Title Case; GitHub docs use sentence case: %r" % t, warn=True)
        for i, l in enumerate(p.lines):
            if PLACEHOLDER_ALL.search(l) or (i not in p.code and PLACEHOLDER_PROSE.search(l)):
                self.check(False, "PLACEHOLDER", "%s:%d" % (n, i + 1), "unfinished text: %r" % l.strip()[:70])
        self.links(n, p)
        self.images(n, p)
        self.alerts(n, p)
        self.code(n, p)
        self.prose(n, p)
        self.tables(n, p)
        self.procedures(n, p)
        self.settings(n, p)
        if self.profile != "simple" and len(self.order) >= 2:
            self.check("<!-- nav:start -->" in p.text, "NAV", n, "no navigation footer markers; run docs_tool.py sync --profile %s" % self.profile)

    def _resolve_target(self, target):
        repo_root = os.path.dirname(self.docs) if os.path.basename(self.docs).lower() == "docs" else self.docs
        raw_path = unquote(target.partition("?")[0])
        if raw_path.startswith("/"):
            return os.path.normpath(os.path.join(repo_root, raw_path.lstrip("/")))
        return os.path.normpath(os.path.join(self.docs, raw_path)) if raw_path else None

    def links(self, n, p):
        for i, _text, target in p.links():
            parts = M.split_link(target)
            if parts is None:
                continue
            f, anc = parts
            dest_path = self._resolve_target(f) if f else p.path
            where = "%s:%d" % (n, i + 1)
            if f and not self.check(os.path.exists(dest_path), "LINK_BROKEN", where, "link to %s: file not found" % f):
                continue
            if anc and dest_path.endswith(".md"):
                dest = self.pages.get(os.path.basename(dest_path)) if os.path.dirname(dest_path) == os.path.normpath(self.docs) else None
                dest = dest or M.Page(dest_path)
                self.check(anc in dest.anchors, "LINK_BROKEN", where, "anchor #%s not found in %s" % (anc, os.path.basename(dest_path)))

    def images(self, n, p):
        m_app = re.match(r"appendix-([a-z])-", n)
        is_guide = self.profile == "user-guide"
        fig_prefix = (str(int(n[:2])) if n in self.chapters else (m_app.group(1).upper() if m_app else None)) if is_guide else None
        require_caption = self.profile in ("comprehensive", "user-guide")
        fig_num = 0
        for i, alt, src in p.images():
            where = "%s:%d" % (n, i + 1)
            if BADGE_URL.search(src):
                continue
            img_path = None if re.match(r"^[a-z]+:", src) else self._resolve_target(src)
            exists = bool(img_path and os.path.exists(img_path))
            if img_path is not None:
                self.check(exists, "IMG_MISSING", where, "image %s not found" % src)
            logo = "logo" in alt.lower() or "logo" in os.path.basename(src).lower()
            self.check(logo or len(alt.split()) >= 4, "IMG_ALT", where, "alt text needs at least four words describing the image: %r" % alt)
            if logo:
                continue
            self.figs += 1
            svg_text = M.read_file(img_path) if exists and (img_path or src).lower().endswith(".svg") else ""
            is_illus = "illustration" in os.path.basename(src.partition("?")[0]).lower() or "illustration, not a live screenshot" in svg_text.lower()
            if re.search(r"\.(png|webp|jpe?g|gif)$", src.partition("?")[0], re.I) or (src.partition("?")[0].lower().endswith(".svg") and not is_illus):
                self.raster_figs += 1
                if img_path is not None and exists:
                    self.local_raster_paths.add(img_path)
            self.check(not BAD_SOURCE.search(src), "FIGURE_SOURCE", where,
                       "use only real screenshots or source-gated illustrations (*-illustration.svg), not %s" % src)
            if p.in_details(i) and is_guide:
                if is_illus and exists and src.lower().endswith(".svg"):
                    self.check("illustration, not a live screenshot" in svg_text.lower(), "ILLUSTRATION_LABEL", where,
                               "an SVG screen illustration must carry the visible stamp 'Illustration, not a live screenshot' (build with docs_tool.py figure)")
                continue
            fig_num += 1
            k = i + 1
            while k < len(p.lines) and not p.lines[k].strip():
                k += 1
            cap_line = p.lines[k].strip() if k < len(p.lines) else ""
            m_num = re.match(r"^\*Figure\s+([A-Z0-9]+(?:\.\d+)?):\s*(.+?)\*$", cap_line)
            m_unnum = re.match(r"^\*Figure:\s*(.+?)\*$", cap_line)
            m_any = m_num or m_unnum
            cap_body = (m_num.group(2) if m_num else (m_unnum.group(1) if m_unnum else "")).strip()
            svg_text = M.read_file(img_path) if exists and src.lower().endswith(".svg") else ""
            is_illus = "illustration" in os.path.basename(src).lower() or "illustration, not a live screenshot" in svg_text.lower()
            if require_caption or is_illus or cap_line.startswith("*Figure"):
                example_cap = "*Figure %s.%d: What it shows.*" % (fig_prefix or "1", fig_num) if is_guide else "*Figure: What it shows.*"
                self.check(bool(m_any) and len(cap_body.split()) >= 3, "FIGURE_CAPTION", where,
                           "follow the figure with an italic caption of 3+ words (%s)" % example_cap)
            if is_guide and m_num and fig_prefix:
                self.check(m_num.group(1) == "%s.%d" % (fig_prefix, fig_num), "NUMBERING", "%s:%d" % (n, k + 1),
                           "expected '*Figure %s.%d:' before %r; run docs_tool.py sync --profile user-guide" % (fig_prefix, fig_num, cap_body))
            if is_illus:
                self.check("illustration" in cap_body.lower(), "ILLUSTRATION_LABEL", "%s:%d" % (n, (k if m_any else i) + 1),
                           'a screen illustration needs "Illustration" in its caption (for example "Illustration, not a live screenshot.")')
                if exists and src.lower().endswith(".svg"):
                    self.check("illustration, not a live screenshot" in svg_text.lower(), "ILLUSTRATION_LABEL", where,
                               "an SVG screen illustration must carry the visible stamp 'Illustration, not a live screenshot' (build with docs_tool.py figure)")

    def alerts(self, n, p):
        per = {}
        for i, kind, body, clean in p.alerts():
            where = "%s:%d" % (n, i + 1)
            self.check(kind in M.KINDS, "ALERT_KIND", where, "[!%s] isn't a GitHub alert; use NOTE, TIP, IMPORTANT, WARNING or CAUTION" % kind)
            self.check(clean, "ALERT_SYNTAX", where, "put [!%s] alone on the first line of the quote" % kind)
            text = " ".join(body)
            boxed = text.startswith("**What you will learn**") or text.startswith("**Key takeaways**")
            if not boxed:
                h = p.section_of(i)
                per[h[0] if h else -1] = per.get(h[0] if h else -1, 0) + 1
            if kind in ("WARNING", "CAUTION") and NEGATIVE.search(text):
                self.check(ALTERNATIVE.search(re.sub(NEGATIVE, "", text)), "UNSAFE_ALTERNATIVE", where,
                           "names something unsafe without the safe alternative (say what to do instead)")
        for h, k in per.items():
            self.check(k <= 2, "ALERT_DENSITY", "%s:%d" % (n, h + 1), "%d alerts in one section; keep two at most" % k, warn=True)

    def code(self, n, p):
        for s, e, lang in p.fences:
            where = "%s:%d" % (n, s + 1)
            self.check(bool(lang), "CODE_LANG", where, "code block without a language tag (```bash, ```powershell, ```yaml, ...)")
            if lang.lower() in SHELL:
                k, before = s - 1, ""
                while k >= 0 and k >= s - 4:
                    if p.lines[k].strip() and k not in p.code:
                        before = p.lines[k]; break
                    k -= 1
                self.check(bool(WHERE.search(before)), "COMMAND_WHERE", where,
                           "say exactly where to run this command in the sentence before it (for example 'In PowerShell, paste:')")
            for k in range(s, e + 1):
                self.secret(n, k, p.lines[k])

    def secret(self, n, k, line):
        for kind, _val in M.find_secrets(line):
            self.check(False, "SECRET_LITERAL", "%s:%d" % (n, k + 1), "looks like a real %s; use a <placeholder>" % kind)

    def prose(self, n, p):
        para, start = [], None
        def flush():
            if para:
                text = " ".join(x.strip() for x in para)
                words = len(text.split())
                if not p.in_details(start) and not text.startswith(("|", "<")):
                    self.check(words <= 70, "BACKGROUND_LONG", "%s:%d" % (n, start + 1),
                               "%d-word paragraph; keep the step short and put background in <details> or a linked page" % words, warn=True)
        for i, l in enumerate(p.lines):
            if i not in p.code and l.strip() and not l.strip().startswith("<!--"):
                self.secret(n, i, l)
            s = l.strip()
            if i in p.code or not s or s.startswith(("#", "|", "<!--", "- ", "* ")) or re.match(r"^\d+\.\s", s) or s.startswith(">"):
                flush(); para, start = [], None
            else:
                if start is None:
                    start = i
                para.append(l)
            if i in p.code or s.startswith(("<!--", "|")) or not s:
                continue
            clean = re.sub(r"`[^`]*`", "", re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", s))
            if s.startswith(("#", "!", "<")):
                continue
            m = PAD_FAIL.search(clean)
            if m:
                self.check(False, "VOICE_PADDING", "%s:%d" % (n, i + 1), "cut %r: state the fact or the action instead (references/voice.md)" % m.group(0))
            m = PAD_WARN.search(clean)
            if m:
                self.check(False, "VOICE_PADDING", "%s:%d" % (n, i + 1), "%r usually pads or minimizes; cut it or say it plainly" % m.group(0), warn=True)
            for sent in re.split(r"(?<=[.!?])\s+", re.sub(r"^\s*(>|[-*]|\d+\.)\s*", "", clean)):
                w = len(sent.split())
                if w > 25:
                    self.check(False, "SENTENCE_LONG", "%s:%d" % (n, i + 1), "%d-word sentence; split it (25 at most)" % w, warn=True)
            if re.match(r"(?i)^\*\*unsafe:\*\*", s):
                self.check(ALTERNATIVE.search(re.sub(NEGATIVE, "", s[10:])), "UNSAFE_ALTERNATIVE", "%s:%d" % (n, i + 1),
                           "an **Unsafe:** line must give the safe alternative")
        flush()

    def tables(self, n, p):
        for i, head, rows in p.tables():
            where = "%s:%d" % (n, i + 1)
            if head and M.plain(head[0]).lower() in CHOICE_HEAD:
                rec = [r for r in rows if "(recommended)" in " ".join(r).lower()]
                self.check(len(rec) == 1, "CHOICE_RECOMMENDED", where, "a choice table needs exactly one row marked (recommended); found %d" % len(rec))
            if [M.plain(h).lower() for h in head[:1]] == ["setting"] and any("recommend" in h.lower() for h in head):
                col = next(k for k, h in enumerate(head) if "recommend" in h.lower())
                for r in rows:
                    self.check(len(r) > col and r[col].strip() not in ("", "-", "—"), "SETTING_RECOMMENDED", where,
                               "setting %r has no recommended value" % (r[0] if r else "?"))
            if self.is_trouble_table(head):
                for r in rows:
                    self.check(len(r) >= 3 and all(c.strip() for c in r[:3]), "TROUBLESHOOTING", where, "every row needs a problem, a likely cause and a fix")

    def procedures(self, n, p):
        i = 0
        L = p.lines
        while i < len(L):
            if i in p.code or not re.match(r"^To [^:]{3,}:\s*$", L[i].strip()):
                i += 1; continue
            start, j = i, i + 1
            while j < len(L) and not L[j].strip():
                j += 1
            steps, results, k = [], 0, j
            while k < len(L):
                s = L[k]
                if re.match(r"^\d+\.\s", s):
                    steps.append((k, s)); k += 1; continue
                if s.startswith((" ", "\t")) or (not s.strip() and k + 1 < len(L) and (re.match(r"^\d+\.\s", L[k + 1]) or L[k + 1].startswith(" "))):
                    if "**Result:**" in s:
                        results += 1
                    k += 1; continue
                break
            where = "%s:%d" % (n, start + 1)
            if any(re.search(r"\*\*[^*]+\*\*", s) for _ln, s in steps):
                self.ui_procs += 1
            self.check(2 <= len(steps) <= 12, "PROCEDURE_STEPS", where, "a procedure has 2 to 12 numbered steps (found %d)" % len(steps))
            self.check(results >= 1, "PROCEDURE_RESULT", where, "say what the reader sees: add an indented **Result:** line, at least after the last step")
            for ln, s in steps:
                body = re.sub(r"^\d+\.\s+", "", s).strip()
                first = re.sub(r"[*_`]", "", body.split(" ")[0]) if body else ""
                self.check(first.lower() not in ("the", "a", "an", "this", "it", "you", "your", "there", "now", "then", "next"), "PROCEDURE_VERB",
                           "%s:%d" % (n, ln + 1), "start the step with the action (a verb): %r" % body[:50], warn=True)
                self.check(len(body.split()) <= 40, "PROCEDURE_STEPS", "%s:%d" % (n, ln + 1), "step over 40 words; one action per step", warn=True)
            i = k

    def settings(self, n, p):
        for i, t, s, e in p.sections(2):
            if not re.search(r"(?i)\b(settings?|fields?|options?)\b", M.plain(t)):
                continue
            h3 = [h for h in p.headings if s < h[0] < e and h[1] == 3]
            for k, (hi, _lvl, ht) in enumerate(h3):
                end = h3[k + 1][0] if k + 1 < len(h3) else e
                block = "\n".join(p.lines[hi:end])
                self.check("**Recommended:**" in block, "SETTING_RECOMMENDED", "%s:%d" % (n, hi + 1),
                           "setting '%s' needs a **Recommended:** line with the safe value" % M.plain(ht))

    # ---------------- chapters (user-guide)
    def chapter(self, n, p):
        h1 = self.h1(n)
        num = int(n[:2])
        self.check(re.match(r"^Chapter %d: \S" % num, h1 or ""), "NUMBERING", n, "the # heading must be 'Chapter %d: <title>'; run docs_tool.py sync --profile user-guide" % num)
        for k, (i, t, s, e) in enumerate(p.sections(2), 1):
            self.check(t.startswith("%d.%d " % (num, k)), "NUMBERING", "%s:%d" % (n, i + 1), "expected '%d.%d ' before %r; run docs_tool.py sync --profile user-guide" % (num, k, t))
        if re.search(r"(?i)troubleshoot", h1 or ""):
            return
        al = p.alerts()
        first_h2 = next((h[0] for h in p.headings if h[1] == 2), len(p.lines))
        obj = [a for a in al if "\n".join(a[2]).startswith("**What you will learn**")]
        if self.check(bool(obj) and obj[0][0] < first_h2 and obj[0][1] == "NOTE", "OBJECTIVES", n,
                      "add a [!NOTE] **What you will learn** box before the first section"):
            items = [re.sub(r"^[-*]\s+", "", b).strip() for b in obj[0][2] if re.match(r"^[-*]\s", b)]
            self.check(2 <= len(items) <= 6, "OBJECTIVES", "%s:%d" % (n, obj[0][0] + 1), "2 to 6 objectives (found %d)" % len(items))
            for it in items:
                self.check(not BAD_OBJECTIVE.search(it), "OBJECTIVE_VERB", "%s:%d" % (n, obj[0][0] + 1),
                           "objectives start with an observable verb, not %r" % it.split()[0])
        tk = [a for a in al if "\n".join(a[2]).startswith("**Key takeaways**")]
        last_h2 = max((h[0] for h in p.headings if h[1] == 2), default=0)
        if self.check(bool(tk) and tk[-1][0] > last_h2 and tk[-1][1] == "TIP", "TAKEAWAYS", n,
                      "end the chapter with a [!TIP] **Key takeaways** box after the last section"):
            items = [b for b in tk[-1][2] if re.match(r"^[-*]\s", b)]
            self.check(2 <= len(items) <= 6, "TAKEAWAYS", "%s:%d" % (n, tk[-1][0] + 1), "2 to 6 takeaways (found %d)" % len(items))

    # ---------------- helpers
    def h1(self, n):
        p = self.pages.get(n)
        h = next((h for h in p.headings if h[1] == 1), None) if p else None
        return M.plain(h[2]) if h else ""

    @staticmethod
    def bare(t):
        return M.NUM_PREFIX.sub("", M.plain(t)).strip().lower()

    @staticmethod
    def is_trouble_table(head):
        return [M.plain(h).lower() for h in head[:3]] == ["problem", "likely cause", "fix"]

    @staticmethod
    def questions(p):
        for i, t, s, e in p.sections(2):
            if re.search(r"(?i)check your understanding", t):
                return [p.lines[k] for k in range(s, e) if re.match(r"^\d+\.\s", p.lines[k])]
        return []

    def report(self, strict=False):
        print("LINT: %d checks, %d failed, %d warnings" % (self.checks, len(self.fails), len(self.warns)))
        for l in self.fails + self.warns:
            print(l)
        return 1 if self.fails or (strict and self.warns) else 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("docs"); ap.add_argument("--strict", action="store_true")
    ap.add_argument("--profile", choices=("auto", "simple", "standard", "comprehensive", "user-guide"), default="auto")
    ap.add_argument("--ui", action="store_true", help="Enforce screenshot targets for UI apps even without 3+ bold-label procedures")
    ap.add_argument("--exclude", action="append", default=[], help="Subdirectory under docs/ to ignore in SUBDIR_UNPROCESSED (repeatable)")
    ap.add_argument("--allow-existing", action="store_true", help="Allow pre-existing glossary.md / revisions.md without textbook markers")
    a = ap.parse_args(argv)
    L = Lint(os.path.abspath(a.docs), profile=a.profile, ui=a.ui, exclude=a.exclude, allow_existing=a.allow_existing)
    L.run()
    return L.report(a.strict)


if __name__ == "__main__":
    sys.exit(main())
