#!/usr/bin/env python3
"""Plan PR CI from the complete Git diff and aggregate stable required checks (#1459).

Only PRs are optimized. The default on an empty, missing or unreadable diff is
all checks, never a skipped CI. No external API or dependency is needed.
"""

import argparse
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys


# Markdown in these trees is part of the compiler, packages, tests, or an
# executable guide. A prose edit there may change an embedded/checked example.
CODE_TREES = {"crates", "std", "packages", "tests", "benches", "debuggers", "editors", "examples", "spec", "skills", ".github"}
CODE_DOCS = {
    "README.md", "AGENTS.md", "CLAUDE.md",
    "docs/error-codes.md", "docs/lints.md", "docs/diagnostics.md", "docs/diagnostic.schema.json",
    "docs/dependencies.md", "docs/platform-support.md", "docs/releasing.md", "docs/packages/dns.md",
}
PLAN_PATHS = {".github/workflows/ci.yml", ".github/scripts/ci_plan.py", "tests/test_ci_plan.py"}
WEBSITE_FILES = {"docs/error-codes.md", "docs/lints.md", ".github/workflows/website.yml"}
WEBSITE_PREFIXES = ("website/", "assets/", "tests/driver/", "editors/vscode/syntaxes/", "packages/", "std/")
HASH = re.compile(r"(?:[0-9a-f]{40}|[0-9a-f]{64})\Z")


def full_plan(fuzz=False):
    return {"code": True, "docs": True, "website": True, "fuzz": fuzz}


def classify(paths, readme_prose_only=False):
    """Union the work needed for the changed paths, including deleted paths.

    README is compiler-adjacent by default; only the Git comparison can prove
    that its executable regions and required contributor references are intact.
    """
    if not paths:
        return full_plan(fuzz=True)
    plan = dict.fromkeys(("code", "docs", "website", "fuzz"), False)
    for path in paths:
        # Git supplies normalized repository-relative paths. Do not silently skip
        # unexpected inputs (including malformed Unicode or a missing filename).
        if not path or path.startswith("/") or ".." in PurePosixPath(path).parts:
            return full_plan(fuzz=True)
        if path in PLAN_PATHS:
            return full_plan(fuzz=path == ".github/workflows/ci.yml" or ".github/workflows/ci.yml" in paths)
        plan["website"] |= path in WEBSITE_FILES or path.startswith(WEBSITE_PREFIXES)
        if path.startswith("website/") or path == ".github/workflows/website.yml":
            continue
        prose = path.endswith(".md") or path == "LICENSE"
        plan["docs"] |= prose or path.startswith("docs/")
        # A Markdown extension does not override a code-root path. Non-Markdown
        # docs (schemas, fixtures, etc.) and unrecognized paths keep full CI.
        critical_doc = path in CODE_DOCS and not (path == "README.md" and readme_prose_only)
        plan["code"] |= (not prose or critical_doc or path.split("/", 1)[0] in CODE_TREES)
    return plan


def git(root, *args):
    return subprocess.run(
        ["git", "-C", str(root), *args], check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60,
    ).stdout


def merge_base(root, base, head):
    if not HASH.fullmatch(base) or not HASH.fullmatch(head):
        raise ValueError("missing or malformed pull-request commit SHA")
    bases = git(root, "merge-base", "--all", base, head).decode("ascii").splitlines()
    if len(bases) != 1 or not HASH.fullmatch(bases[0]):
        raise ValueError("pull request has no unique merge base")
    return bases[0]


def paths_between(root, ancestor, head):
    raw = git(root, "diff", "--name-only", "--no-renames", "--no-ext-diff", "-z", ancestor, head, "--")
    if not raw:
        return []
    if not raw.endswith(b"\0"):
        raise ValueError("truncated Git path list")
    return [path.decode("utf-8", errors="strict") for path in raw[:-1].split(b"\0")]


def changed_paths(root, base, head):
    """Three-dot PR diff with no path truncation and both ends of a rename."""
    return paths_between(root, merge_base(root, base, head), head)


def readme_checked_regions(data):
    """Return exact checked README regions, or None when their shape is uncertain.

    The Carrot check_docs reads one stdout marker and its Carrot example; the
    release/platform checks also require particular README references. Require
    these contracts before allowing prose-only gating, and compare every fenced
    block conservatively (installation/build/console commands are not prose).
    """
    text = data.decode("utf-8", errors="strict")
    lines = text.splitlines(keepends=True)
    plain = [line.rstrip("\r\n") for line in lines]
    if text.count("<!-- check-docs") != 1 or text.count("<!-- /check-docs") != 1:
        return None
    starts = [i for i, line in enumerate(plain) if re.fullmatch(r"<!-- check-docs: stdout=.+ -->", line)]
    ends = [i for i, line in enumerate(plain) if line == "<!-- /check-docs -->"]
    if len(starts) != 1 or len(ends) != 1:
        return None
    start, end = starts[0], ends[0]
    # Match the checked README example's exact fences, requiring a single
    # nonempty Carrot block and a nonempty expected stdout.
    if end - start < 4 or plain[start + 1] != "```carrot" or plain[end - 1] != "```":
        return None
    if not any(line.strip() for line in plain[start + 2:end - 1]):
        return None
    if any(line.lstrip().startswith(("```", "~~~")) for line in plain[start + 2:end - 1]):
        return None
    required = ("docs/releasing.md", "docs/platform-support.md", "install.sh", "install.ps1")
    if not all(reference in text for reference in required):
        return None

    # Refuse an unterminated or malformed fenced region rather than infer that
    # an executable example is unchanged. The marker must surround an actual
    # top-level fenced block, not be text quoted inside another code block.
    fences = []
    opening = None
    for i, line in enumerate(plain):
        if opening is None:
            match = re.match(r"^\s*(`{3,}|~{3,})(.*)$", line)
            if match:
                opening = (i, match.group(1))
        else:
            first, delimiter = opening
            trimmed = line.strip()
            if trimmed.startswith(delimiter) and all(ch == delimiter[0] for ch in trimmed):
                fences.append((first, i))
                opening = None
    if opening is not None or (start + 1, end - 1) not in fences:
        return None
    return (tuple(lines[start:end + 1]), tuple(tuple(lines[first:last + 1]) for first, last in fences))


def readme_is_prose_only(root, ancestor, head):
    """A README rename/delete/malformed blob cannot qualify for the docs-only path."""
    try:
        before = readme_checked_regions(git(root, "cat-file", "blob", f"{ancestor}:README.md"))
        after = readme_checked_regions(git(root, "cat-file", "blob", f"{head}:README.md"))
        return before is not None and before == after
    except (OSError, ValueError, UnicodeError, subprocess.SubprocessError):
        return False


def plan_for_event(root, event, base="", head=""):
    if event != "pull_request":
        # The long fuzz job was schedule/manual-only before path gating. Pushes
        # to main retain every regular check, and scheduled/manual runs retain all.
        return full_plan(fuzz=event != "push")
    try:
        ancestor = merge_base(root, base, head)
        paths = paths_between(root, ancestor, head)
        prose_only = "README.md" in paths and readme_is_prose_only(root, ancestor, head)
        return classify(paths, readme_prose_only=prose_only)
    except (OSError, ValueError, UnicodeError, subprocess.SubprocessError) as error:
        print(f"Cannot determine PR changes ({error}); running all checks", file=sys.stderr)
        return full_plan(fuzz=True)


def emit_plan(plan, output):
    lines = "".join(f"{key}={str(value).lower()}\n" for key, value in plan.items())
    with open(output, "a", encoding="utf-8") as file:
        file.write(lines)
    print(lines, end="")


def decision_env(env, name):
    value = env.get(name)
    if value not in ("true", "false"):
        raise ValueError(f"missing or invalid decision {name}: {value!r}")
    return value == "true"


def verify_results(env, workflow):
    """Success requires a successful planner and every needed job successful.

    Also reject unexpected job states (including failed/cancelled unneeded jobs),
    so missing outputs, accidental gating and platform guard regressions are visible.
    """
    if env.get("CHANGES_RESULT") != "success":
        return [f"changes: expected success, got {env.get('CHANGES_RESULT')!r}"]
    try:
        if workflow == "website":
            expected = {
                "BUILD_RESULT": decision_env(env, "WEBSITE_NEEDED"),
                "DEPLOY_RESULT": decision_env(env, "PUBLISH_NEEDED"),
            }
        else:
            code = decision_env(env, "CODE_NEEDED")
            public = decision_env(env, "PUBLIC_REPO")
            expected = {
                "DOCS_RESULT": decision_env(env, "DOCS_NEEDED"),
                "LINUX_RESULT": code,
                "ARM_RESULT": code and public,
                "MACOS_RESULT": code,
                "WINDOWS_RESULT": code,
                "FUZZ_RESULT": decision_env(env, "FUZZ_NEEDED"),
            }
    except ValueError as error:
        return [str(error)]
    problems = []
    for name, needed in expected.items():
        wanted = "success" if needed else "skipped"
        if env.get(name) != wanted:
            problems.append(f"{name}: expected {wanted}, got {env.get(name)!r}")
    return problems


def heading_slugs(text):
    # Match the repository's existing check_docs rules for GitHub Markdown links.
    slugs = set()
    for line in text.splitlines():
        match = re.match(r"^#+[ \t]+(.*)$", line)
        if match:
            heading = re.sub(r"\[([^]]*)\]\([^)]*\)", r"\1", match.group(1).strip(" \t"))
            slug = re.sub(r"[^a-z0-9_\- ]", "", heading.lower()).replace(" ", "-")
            slugs.add(slug)
    return slugs


def static_docs(root):
    """Cheap link and anchor checks over the actual repository, not a stale compiler.

    Exclusions match the existing Carrot check_docs; website links/examples have
    their own full workflow. Scan every tracked Markdown file so a deleted or
    renamed target is noticed even if the referring Markdown file was untouched.
    """
    files = git(root, "ls-files", "-z", "--", "*.md").decode("utf-8").split("\0")
    problems = []
    count = 0
    for name in sorted(filter(None, files)):
        path = PurePosixPath(name)
        if set(path.parts) & {".git", "target", "website", "node_modules", ".venv"} or path.parts[:2] == ("tests", "markdown"):
            continue
        source = root / path
        if not source.resolve().is_relative_to(root.resolve()) or not source.is_file():
            problems.append(f"{name}: missing or external tracked Markdown file")
            continue
        fenced = False
        for line_num, line in enumerate(source.read_text(encoding="utf-8").splitlines(), 1):
            if line.lstrip().startswith(("```", "~~~")):
                fenced = not fenced
                continue
            if fenced:
                continue
            targets = re.findall(r"\]\(([^)]*)\)", line)
            if name == "README.md":
                targets.extend(re.findall(r"\b(?:href|src)=[\"']([^\"']+)[\"']", line))
            for target in targets:
                if not target or target.startswith(("http://", "https://", "mailto:", "tel:")):
                    continue
                count += 1
                link, _, anchor = target.partition("#")
                resolved = (source.parent / link.replace("%20", " ")).resolve() if link else source.resolve()
                if not resolved.is_relative_to(root.resolve()) or not resolved.exists():
                    problems.append(f"{name}:{line_num}: broken link: {target}")
                elif anchor and (not resolved.is_file() or anchor not in heading_slugs(resolved.read_text(encoding="utf-8"))):
                    problems.append(f"{name}:{line_num}: no heading matches the anchor: {target}")
    license_file = root / "LICENSE"
    if not license_file.is_file() or not license_file.read_bytes().strip():
        problems.append("LICENSE is missing or empty")
    print(f"Checked {count} local Markdown links and anchors")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("changes", "verify-ci", "verify-website", "docs"))
    parser.add_argument("--root", type=Path, default=Path.cwd())
    args = parser.parse_args()
    if args.command == "changes":
        plan = plan_for_event(args.root, os.environ.get("GITHUB_EVENT_NAME", ""), os.environ.get("PR_BASE", ""), os.environ.get("PR_HEAD", ""))
        emit_plan(plan, os.environ["GITHUB_OUTPUT"])
        return 0
    if args.command == "docs":
        problems = static_docs(args.root)
    else:
        problems = verify_results(os.environ, "website" if args.command == "verify-website" else "ci")
    for problem in problems:
        print(problem, file=sys.stderr)
    return int(bool(problems))


if __name__ == "__main__":
    raise SystemExit(main())
