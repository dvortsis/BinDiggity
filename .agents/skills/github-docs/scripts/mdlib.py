"""Markdown helpers shared by docs_tool.py, discover.py, and lint_docs.py: GitHub anchors, headings, links, alerts,
tables, lists, code blocks, <details> regions, and the single shared secret detector."""
import os, re

FENCE = re.compile(r"^(\s{0,6})(`{3,}|~{3,})\s*([\w+#.-]*)")
HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")
LINK = re.compile(r"(?<!!)\[([^\]]*)\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
IMAGE = re.compile(r"!\[([^\]]*)\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
HTML_IMG = re.compile(r"<img\b[^>]*>", re.I)
HTML_COMMENT = re.compile(r"<!--.*?-->", re.S)
ALERT = re.compile(r"^\s*>\s*\[!(\w+)\]\s*$")
ALERT_ANY = re.compile(r"^\s*>\s*\[!(\w*)\]")
KINDS = ("NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION")
NUM_PREFIX = re.compile(r"^(?:Chapter\s+\d+:\s*|Appendix\s+[A-Z]:\s*|\d+(?:\.\d+)*\.?\s+)")


def read_file(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read()


def write_file(path, text):
    """UTF-8 with LF line endings, so pages look the same in every editor and diff."""
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(text)


def plain(text):
    """Heading text as GitHub renders it: stash code spans before stripping HTML tags and emphasis markers."""
    codes = []
    def _stash(m):
        codes.append(m.group(1))
        return "\x00CODE%d\x00" % (len(codes) - 1)
    t = re.sub(r"`([^`]+)`", _stash, text)
    t = re.sub(r"!\[([^\]]*)\]\([^)]*\)", r"\1", t)
    t = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", t)
    t = re.sub(r"<[^>]+>", "", t)
    t = re.sub(r"(\*\*|\*|~~)", "", t)
    t = re.sub(r"(?<!\w)__([^_]+)__(?!\w)", r"\1", t)
    t = re.sub(r"(?<!\w)_([^_]+)_(?!\w)", r"\1", t)
    t = re.sub(r"\x00CODE(\d+)\x00", lambda m: codes[int(m.group(1))], t)
    return t.strip()


def slug(text):
    """GitHub's heading anchor: lowercase, keep letters, digits, spaces, hyphens and underscores, spaces to hyphens."""
    t = plain(text).lower()
    t = re.sub(r"[^\w\- ]", "", t, flags=re.UNICODE)
    return t.replace(" ", "-")


class Page:
    def __init__(self, path, text=None):
        self.path = path
        self.name = os.path.basename(path)
        self.text = text if text is not None else read_file(path)
        self.lines = self.text.split("\n")
        self._scan()

    def _scan(self):
        self.code = set()          # line indexes inside fenced code (fence lines included)
        self.fences = []           # (start, end, lang)
        self.headings = []         # (line, level, text)
        self.html_headings = {}    # start_line -> end_line (inclusive)
        open_f = None
        for i, line in enumerate(self.lines):
            m = FENCE.match(line)
            if open_f is not None:
                self.code.add(i)
                # Closing fence indent must not exceed opening fence indent by more than 3 spaces
                if (m and m.group(2)[0] == open_f[1][0] and len(m.group(2)) >= len(open_f[1])
                        and not m.group(3) and len(m.group(1)) <= len(open_f[3]) + 3):
                    self.fences.append((open_f[0], i, open_f[2])); open_f = None
                continue
            if m:
                open_f = (i, m.group(2), m.group(3), m.group(1)); self.code.add(i); continue
            h = HEADING.match(line)
            if h:
                self.headings.append((i, len(h.group(1)), h.group(2)))
        if open_f is not None:
            self.fences.append((open_f[0], len(self.lines) - 1, open_f[2]))
        if not any(lvl == 1 for _, lvl, _ in self.headings):
            i = 0
            while i < len(self.lines):
                if i not in self.code and re.search(r"<h1\b", self.lines[i], re.I):
                    chunk = self.lines[i]
                    j = i
                    while "</h1>" not in chunk.lower() and j + 1 < len(self.lines) and j - i < 10:
                        j += 1
                        chunk += " " + self.lines[j]
                    m_h1 = re.search(r"<h1\b[^>]*>(.*?)</h1>", chunk, re.I | re.S)
                    if m_h1:
                        inner = re.sub(r"<[^>]+>", "", m_h1.group(1))
                        inner = re.sub(r"\s+", " ", inner).strip()
                        self.headings.append((i, 1, inner))
                        self.html_headings[i] = j
                        self.headings.sort(key=lambda h: h[0])
                        break
                i += 1
        self.anchors = {}
        seen = {}
        for i, lvl, t in self.headings:
            s = slug(t)
            if s in seen:
                seen[s] += 1; s = "%s-%d" % (s, seen[s])
            else:
                seen[s] = 0
            self.anchors[s] = i
        for i, line in enumerate(self.lines):  # explicit anchors: <a id="x"></a> / <a name="x">
            for m in re.finditer(r"<a\s+(?:id|name)=\"([^\"]+)\"", line):
                self.anchors.setdefault(m.group(1), i)
        self.details = []          # (start, end) line ranges of <details> blocks
        stack = []
        for i, line in enumerate(self.lines):
            if i in self.code:
                continue
            if re.search(r"<details\b", line, re.I):
                stack.append(i)
            if re.search(r"</details>", line, re.I) and stack:
                self.details.append((stack.pop(), i))
        self.comment_lines = set()
        in_cmt = False
        for i, line in enumerate(self.lines):
            if i in self.code:
                continue
            no_inline = re.sub(r"`[^`]*`", "", line)
            if "<!--" in no_inline and "-->" not in no_inline and not re.search(r"<!--\s*(?:index|contents|nav):", no_inline):
                in_cmt = True; self.comment_lines.add(i); continue
            if in_cmt:
                self.comment_lines.add(i)
                if "-->" in no_inline:
                    in_cmt = False

    def in_details(self, i):
        return any(a <= i <= b for a, b in self.details)

    def text_lines(self):
        """(index, line) for lines outside fenced code."""
        return [(i, l) for i, l in enumerate(self.lines) if i not in self.code]

    def links(self):
        out = []
        for i, l in self.text_lines():
            clean = HTML_COMMENT.sub("", re.sub(r"`[^`]*`", "", l))
            if i in self.comment_lines:
                continue
            for m in LINK.finditer(clean):
                out.append((i, m.group(1), m.group(2)))
        return out

    def images(self):
        out = []
        for i, l in self.text_lines():
            if i in self.comment_lines:
                continue
            clean = HTML_COMMENT.sub("", l)
            for m in IMAGE.finditer(clean):
                out.append((i, m.group(1), m.group(2)))
            for m in HTML_IMG.finditer(clean):
                src = re.search(r"src=\"([^\"]+)\"", m.group(0)); alt = re.search(r"alt=\"([^\"]*)\"", m.group(0))
                out.append((i, alt.group(1) if alt else "", src.group(1) if src else ""))
        return out

    def alerts(self):
        """(line, kind, body lines) for each blockquote that starts with [!KIND]."""
        out, i = [], 0
        while i < len(self.lines):
            if i not in self.code:
                m = ALERT_ANY.match(self.lines[i])
                if m:
                    body, j = [], i + 1
                    while j < len(self.lines) and self.lines[j].lstrip().startswith(">"):
                        body.append(re.sub(r"^\s*>\s?", "", self.lines[j])); j += 1
                    out.append((i, m.group(1), body, bool(ALERT.match(self.lines[i]))))
                    i = j; continue
            i += 1
        return out

    def tables(self):
        """(line, header cells, rows) for pipe tables outside code."""
        out, i = [], 0
        while i < len(self.lines) - 1:
            if i not in self.code and self.lines[i].strip().startswith("|") and re.match(r"^\s*\|?\s*:?-{3,}", self.lines[i + 1]):
                head = cells(self.lines[i]); rows, j = [], i + 2
                while j < len(self.lines) and self.lines[j].strip().startswith("|"):
                    rows.append(cells(self.lines[j])); j += 1
                out.append((i, head, rows)); i = j; continue
            i += 1
        return out

    def section_of(self, i):
        """The nearest heading at or above line i: (line, level, text) or None."""
        prev = None
        for h in self.headings:
            if h[0] <= i:
                prev = h
            else:
                break
        return prev

    def sections(self, level=2):
        """[(heading line, text, start, end)] for headings of this level; end is exclusive."""
        hs = [h for h in self.headings if h[1] <= level]
        out = []
        for k, (i, lvl, t) in enumerate(hs):
            if lvl != level:
                continue
            end = next((h[0] for h in hs[k + 1:] if h[1] <= level), len(self.lines))
            out.append((i, t, i, end))
        return out


def cells(line):
    s = line.strip()
    if s.startswith("|"):
        s = s[1:]
    if s.endswith("|"):
        s = s[:-1]
    return [c.strip() for c in re.split(r"(?<!\\)\|", s)]


def split_link(target):
    """('file.md', 'anchor') from a link target; strips ?query; file '' means this page."""
    if re.match(r"^[a-z][\w+.-]*:", target):
        return None
    no_q, _, _ = target.partition("?")
    f, _, a = target.partition("#")
    if "?" in f:
        f = f.partition("?")[0]
    return f, a


# ---------------------------------------------------------------- shared secret classifier & masker
_SECRET_KEY_EXEMPT = re.compile(
    r"(?i)(?:_(?:file|path|ttl|min_length|max_length|length|endpoint|url|header|type|mode|name|issuer|audience|scope|dir|count|limit|days|hours|seconds|ms|timeout|enabled|flag|ref)$"
    r"|^max_tokens$|^passport(?:_url|_host|_endpoint)?$|^secret_?name$"
    r"|^token_?(?:endpoint|url|type|header|ttl|issuer)$"
    r"|^auth_?(?:mode|type|url|host|issuer|endpoint)$"
    r"|^password_?(?:policy|file|min|max|min_length|max_length|reset|hash_alg)$)"
)
_SECRET_KEY = re.compile(
    r"(?i)(?:^|_)(?:password|passwd|pwd|pass|secret|token|api_?key|access_?key|private_?key|client_?secret|auth)(?:$|_)"
    r"|(?:password|passwd|secret|token|apikey|accesskey|privatekey|clientsecret)$"
)
_SECRET_KV = re.compile(
    r"(?i)(?:^|[\s\"'`;,&?(\[=])([A-Za-z_][A-Za-z0-9_]*)"
    r"[\"']?\s*[:=]\s*[\"']?([^\s\"'`;,&?)\]]+)"
)
_URL_CREDS = re.compile(r"([a-z][a-z0-9+.-]*://)([^/\s:@]*):([^\s\"'`;,|]+)@([A-Za-z0-9._\-\[\]:]+)", re.I)
_HTTP_BASIC = re.compile(r"(?i)\b(?:curl|wget)\b[^\n]*?(?:--user[=\s]|-u\s+)[\"']?([^:\s\"']+):([^\s\"']+)")
_TOKEN_SHAPES = re.compile(
    r"(?<![A-Za-z0-9])("
    r"ghp_[A-Za-z0-9]{20,}"
    r"|gho_[A-Za-z0-9]{20,}"
    r"|ghs_[A-Za-z0-9]{20,}"
    r"|github_pat_[A-Za-z0-9_]{20,}"
    r"|glpat-[A-Za-z0-9_\-]{20,}"
    r"|npm_[A-Za-z0-9]{20,}"
    r"|sk-(?:ant-|proj-)(?=[A-Za-z0-9_-]*[0-9])(?=[A-Za-z0-9_-]*[A-Z])[A-Za-z0-9_-]{16,}"
    r"|sk-(?=[A-Za-z0-9]*[0-9])(?=[A-Za-z0-9]*[A-Z])[A-Za-z0-9]{24,}"
    r"|AKIA[0-9A-Z]{16}"
    r"|xox[bap]-[A-Za-z0-9-]{20,}"
    r"|-----BEGIN [A-Z ]*PRIVATE KEY-----"
    r")"
)
_SAFE_EXACT_WORDS = re.compile(
    r"(?i)^(?:none|null|true|false|enabled|disabled|masked|generated|required|optional|configured|set|unset|"
    r"string|str|bytes|number|int|bool|boolean|object|secret|token|password|key|redacted|placeholder|dummy|changeme|example)$"
)
_SAFE_VALUE = re.compile(
    r"^(?:"
    r"<[^>]+>"
    r"|x{4,}|\*{4,}|\.{3,}"
    r"|\$\{\{[^}]+\}\}"
    r"|\$\{[A-Za-z_][A-Za-z0-9_]*(?:[:?-][^}]*)?\}"
    r"|\$(?:env:)?[A-Za-z_][A-Za-z0-9_]*"
    r"|%(?:[A-Za-z_][A-Za-z0-9_]*)%"
    r"|(?:process\.env|import\.meta\.env|os\.environ|os\.getenv|System\.getenv|env)\b.*"
    r"|[A-Za-z_][A-Za-z0-9_]*\.[A-Za-z_][A-Za-z0-9_.]*"
    r"|[A-Za-z_][A-Za-z0-9_.]*\(.*\)"
    r"|/(?:run|etc|var)/secrets/[^\s]+"
    r"|https?://[^\s]+"
    r"|(?i:(?:example|your|changeme|redacted|placeholder|dummy|test)[_-].*)"
    r")$"
)


def is_secret_key(key):
    k = str(key).strip()
    if not k:
        return False
    norm = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", k).lower()
    if _SECRET_KEY_EXEMPT.search(k) or _SECRET_KEY_EXEMPT.search(norm):
        return False
    return bool(_SECRET_KEY.search(norm))


def is_safe_secret_value(val):
    v = str(val).strip().strip("\"'")
    if not v:
        return True
    if v.startswith(("<", "${", "${{", "$env:", "/run/secrets/", "/etc/")):
        return True
    if _SAFE_EXACT_WORDS.fullmatch(v):
        return True
    return bool(_SAFE_VALUE.fullmatch(v))


def _is_real_url_password(m):
    pw = m.group(3)
    if re.match(r"^\d+/", pw):
        return False
    if not pw or re.match(r"^(?:<[^>]+>|\$\{[^}]+\}|\$(?:env:)?[A-Za-z_]\w*|x{4,}|\*{4,}|password|pass|secret|changeme|redacted|example|placeholder)$", pw, re.I):
        return False
    return True


def _iter_kv_candidates(line):
    # Yield (key, val, sep, tail) including nested key=val pairs inside values like DB_CONN=Server=db;Password=...
    for m in _SECRET_KV.finditer(line):
        key, val = m.group(1), m.group(2)
        sep = line[m.end(1):m.start(2)]
        tail = line[m.start(2):m.start(2) + 48]
        yield key, val, sep, tail
        if "=" in val:
            padded = " " + val
            for nm in _SECRET_KV.finditer(padded):
                nkey, nval = nm.group(1), nm.group(2)
                yield nkey, nval, padded[nm.end(1):nm.start(2)], padded[nm.start(2):]


def find_secrets(line):
    """Return list of (kind, secret_value) findings for one line of code/prose/table/config."""
    findings = []
    for m in _URL_CREDS.finditer(line):
        if _is_real_url_password(m):
            findings.append(("URL credentials", m.group(3)))
    for m in _HTTP_BASIC.finditer(line):
        pw = m.group(2)
        if not is_safe_secret_value(pw) and pw.lower() not in ("password", "pass", "secret"):
            findings.append(("basic-auth credentials", pw))
    for key, val, sep, tail in _iter_kv_candidates(line):
        if not is_secret_key(key):
            continue
        val_clean = val.strip().strip("\"'")
        if len(val_clean) < 6 or is_safe_secret_value(val_clean):
            continue
        # Skip dotted calls even when regex stopped at punctuation (e.g. getpass.getpass())
        if re.match(r"^[A-Za-z_][A-Za-z0-9_.]*\(", tail):
            continue
        # For prose descriptions after key: (no = sign), skip obvious prose/protocol labels.
        norm_k = key.lower()
        if ":" in sep and "=" not in sep:
            if norm_k == "auth" and re.match(r"^(?:oauth\d*|saml\d*|oidc|ldap|sso|mtls|basic|bearer|enabled|disabled|required|optional|tailscale|wireguard)\b", val_clean, re.I):
                continue
            if not re.search(r"[0-9_@#$%^&*!+=]", val_clean):
                if norm_k in ("auth", "pass") or re.match(r"^[A-Za-z]+\s+(?:in|from|on|by|via|or|and|to|for|with|is|must|should|twelve|\w+\s+\w+)\b", tail, re.I):
                    continue
        findings.append((key, val_clean))
    for m in _TOKEN_SHAPES.finditer(line):
        findings.append(("access token or private key", m.group(1)))
    return findings


def mask_secret_text(text):
    """Redact credentials, URL userinfo, HTTP basic-auth flags, and known token shapes from arbitrary text."""
    def _mask_url(m):
        return "%s<masked>:<masked>@%s" % (m.group(1), m.group(4)) if _is_real_url_password(m) else m.group(0)
    def _mask_kv(m):
        key, val = m.group(1), m.group(2)
        if is_secret_key(key) and len(val) >= 4 and not is_safe_secret_value(val):
            return m.group(0)[:-len(val)] + "<masked>"
        return m.group(0)
    out = _URL_CREDS.sub(_mask_url, str(text))
    out = _HTTP_BASIC.sub(lambda m: m.group(0).replace(m.group(2), "<masked>") if not is_safe_secret_value(m.group(2)) else m.group(0), out)
    # Run twice so nested values (DB_CONN=Server=db;Password=..., Environment="DB_PASSWORD=...") are masked too.
    out = _SECRET_KV.sub(_mask_kv, out)
    out = _SECRET_KV.sub(_mask_kv, out)
    out = _TOKEN_SHAPES.sub("<masked>", out)
    return out


_CANONICAL_TOPIC_ORDER = (
    "index.md", "overview.md", "architecture.md", "getting-started.md",
    "installation.md", "install.md", "quickstart.md", "usage.md",
    "configuration.md", "config.md", "settings.md", "settings-reference.md",
    "security.md", "operations.md", "deployment.md", "backups.md", "updates.md",
    "troubleshooting.md", "faq.md",
)


def guide_pages(docs):
    """Ordered guide pages: README, chapters, appendices, glossary, revisions, index (those that exist)."""
    names = sorted(os.listdir(docs))
    chapters = [n for n in names if re.fullmatch(r"\d{2}-[\w-]+\.md", n)]
    appx = sorted(n for n in names if re.fullmatch(r"appendix-[a-z]-[\w-]+\.md", n))
    tail = [n for n in ("glossary.md", "revisions.md", "index.md") if n in names]
    head = ["README.md"] if "README.md" in names else []
    return head + chapters + appx + tail, chapters, appx


def topic_pages(docs):
    """Ordered topic pages: README (if present), then manual README links (outside <!-- contents -->), canonical, alpha."""
    names = sorted(n for n in os.listdir(docs) if n.lower().endswith(".md") and os.path.isfile(os.path.join(docs, n)))
    reserved = {"README.md", "SHOTLIST.md"}
    raw_topics = [n for n in names if n not in reserved]
    linked_order = []
    readme = os.path.join(docs, "README.md")
    if os.path.isfile(readme):
        rtxt = read_file(readme)
        # Exclude the auto-generated contents block so new pages still slot into canonical order.
        rtxt_manual = re.sub(r"<!--\s*contents:start\s*-->.*?<!--\s*contents:end\s*-->", "", rtxt, flags=re.S)
        for m in LINK.finditer(rtxt_manual):
            f, _a = (split_link(m.group(2)) or ("", ""))
            bn = os.path.basename(f)
            if bn in raw_topics and bn not in linked_order:
                linked_order.append(bn)
    def sort_key(n):
        if n in linked_order:
            return (0, linked_order.index(n), n.lower())
        low = n.lower()
        if low in _CANONICAL_TOPIC_ORDER:
            return (1, _CANONICAL_TOPIC_ORDER.index(low), low)
        return (2, 0, low)
    topics = sorted(raw_topics, key=sort_key)
    head = ["README.md"] if "README.md" in names else []
    return head + topics, topics


def detect_profile(target):
    """Infer profile ('simple', 'standard', 'comprehensive', or 'user-guide') from a file or docs folder."""
    if os.path.isfile(target):
        return "simple"
    if not os.path.isdir(target):
        return "standard"
    names = sorted(n for n in os.listdir(target) if n.lower().endswith(".md") and os.path.isfile(os.path.join(target, n)))
    has_numbered = any(re.fullmatch(r"\d{2}-[\w-]+\.md", n) for n in names)
    has_guide_markers = has_numbered and (
        ("glossary.md" in names and "index.md" in names and "revisions.md" in names)
        or any(re.search(r"(?m)^#\s+Chapter\s+\d+:", read_file(os.path.join(target, n)))
               for n in names if re.fullmatch(r"\d{2}-[\w-]+\.md", n))
    )
    if has_guide_markers:
        return "user-guide"
    other_md = [n for n in names if n not in ("README.md", "SHOTLIST.md")]
    if not other_md:
        return "simple"
    readme = os.path.join(target, "README.md")
    if os.path.isfile(readme):
        text = read_file(readme)
        if re.search(r"(?im)^##\s+where to find each task\s*$", text) or "<!-- contents:start -->" in text:
            return "comprehensive"
    return "standard"


def extra_subdirs_md(docs):
    """Return relative paths of Markdown files in subdirectories (excluding images/)."""
    found = []
    for d, dirs, files in os.walk(docs):
        dirs[:] = sorted(x for x in dirs if x.lower() not in ("images", "node_modules", ".git", "__pycache__"))
        if os.path.abspath(d) == os.path.abspath(docs):
            continue
        for f in sorted(files):
            if f.lower().endswith(".md"):
                found.append(os.path.relpath(os.path.join(d, f), docs).replace(os.sep, "/"))
    return found
