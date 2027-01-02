#!/usr/bin/env python3
"""Offline regression tests for path-aware CI and stable required statuses (#1459)."""

import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".github/scripts"))
import ci_plan  # noqa: E402 -- shared implementation used by the workflows


def expected(code=False, docs=False, website=False, fuzz=False):
    return {"code": code, "docs": docs, "website": website, "fuzz": fuzz}


class PlanTests(unittest.TestCase):
    def test_docs_and_website_have_no_compiler_matrix(self):
        for path in ("docs/notes.md", "docs/guide/new.md", "CHANGELOG.md", "LICENSE"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(docs=True))
        for path in ("website/src/content/docs/guide.md", "website/scripts/build-reference-pages.mjs", ".github/workflows/website.yml"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(website=True))

    def test_code_and_docs_compose_and_website_dependencies_are_kept(self):
        for path in ("crates/foo/src/lib.rs", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "debuggers/gdb/printer.py", "benches/example.ct", "tests/m01/check.ct", ".github/scripts/retry.sh", "unknown.ext"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(code=True))
        for path in ("README.md", "CLAUDE.md", "AGENTS.md", "spec/grammar.md", "skills/carrot/SKILL.md", "docs/diagnostic.schema.json", "docs/platform-support.md", "crates/foo/README.md", "tests/README.md", "debuggers/README.md", "docs/releasing.md"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(code=True, docs=True))
        for path in ("std/src/lib.ct", "packages/compress/src/lib.ct", "assets/logo.svg", "tests/driver/src/harness.ct", "editors/vscode/syntaxes/carrot.json"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(code=True, website=True))
        for path in ("docs/error-codes.md", "docs/lints.md", "packages/foo/README.md"):
            with self.subTest(path=path):
                self.assertEqual(ci_plan.classify([path]), expected(code=True, docs=True, website=True))
        self.assertEqual(ci_plan.classify(["docs/note.md", "crates/foo/main.rs", "website/index.html"]), expected(True, True, True))
        self.assertEqual(ci_plan.classify(["docs/note.md", ".github/workflows/ci.yml"]), expected(True, True, True, True))
        self.assertEqual(ci_plan.classify([".github/scripts/ci_plan.py", "tests/test_ci_plan.py"]), expected(True, True, True))
        self.assertEqual(ci_plan.classify([".github/scripts/ci_plan.py", ".github/workflows/ci.yml"]), expected(True, True, True, True))

    def test_non_pr_full_coverage_and_indeterminate_pr_fail_closed(self):
        self.assertEqual(ci_plan.plan_for_event(ROOT, "push"), expected(True, True, True))
        for event in ("schedule", "workflow_dispatch", "unknown"):
            self.assertEqual(ci_plan.plan_for_event(ROOT, event), expected(True, True, True, True))
        self.assertEqual(ci_plan.classify([]), expected(True, True, True, True))
        self.assertEqual(ci_plan.classify(["../outside.md"]), expected(True, True, True, True))
        with contextlib.redirect_stderr(io.StringIO()) as stderr:
            self.assertEqual(ci_plan.plan_for_event(ROOT, "pull_request", "not-a-sha", ""), expected(True, True, True, True))
            with patch.object(ci_plan, "git", side_effect=subprocess.TimeoutExpired("git", 60)):
                self.assertEqual(ci_plan.plan_for_event(ROOT, "pull_request", "a" * 40, "b" * 40), expected(True, True, True, True))
            self.assertIn("running all checks", stderr.getvalue())

    def test_workflow_command_writes_outputs_and_returns_failed_status(self):
        script = ROOT / ".github/scripts/ci_plan.py"
        with tempfile.TemporaryDirectory() as tmp:
            output_file = Path(tmp) / "outputs"
            env = {**os.environ, "GITHUB_EVENT_NAME": "push", "GITHUB_OUTPUT": str(output_file)}
            subprocess.run([sys.executable, "-B", str(script), "changes"], env=env, check=True, capture_output=True)
            self.assertEqual(output_file.read_text(), "code=true\ndocs=true\nwebsite=true\nfuzz=false\n")
        env = {**os.environ, "CHANGES_RESULT": "success", "WEBSITE_NEEDED": "false", "BUILD_RESULT": "skipped", "PUBLISH_NEEDED": "false", "DEPLOY_RESULT": "skipped"}
        command = [sys.executable, "-B", str(script), "verify-website"]
        self.assertEqual(subprocess.run(command, env=env, capture_output=True).returncode, 0)
        failed = subprocess.run(command, env={**env, "BUILD_RESULT": "cancelled"}, capture_output=True)
        self.assertEqual(failed.returncode, 1)
        self.assertIn(b"expected skipped", failed.stderr)

    def test_readme_prose_only_requires_unchanged_checked_regions_in_git(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def git(*args):
                return ci_plan.git(root, *args).decode().strip()

            def commit(text):
                (root / "README.md").write_text(text, encoding="utf-8")
                git("add", "README.md")
                git("commit", "-qm", "README revision")
                return git("rev-parse", "HEAD")

            git("init", "-q")
            git("config", "user.name", "CI README fixture")
            git("config", "user.email", "fixture@example.invalid")
            git("config", "commit.gpgsign", "false")
            region = '<!-- check-docs: stdout=hello -->\n```carrot\nfn main() { println("hello") }\n```\n<!-- /check-docs -->\n'
            shell = "```sh\ncarrot build\n```\n"
            refs = "See docs/releasing.md, docs/platform-support.md, install.sh and install.ps1.\n"
            original = "# Old introduction\n\n" + refs + "\n" + region + "\n" + shell
            base = commit(original)
            prose = original.replace("Old introduction", "Friendly new introduction")
            head = commit(prose)
            self.assertEqual(ci_plan.changed_paths(root, base, head), ["README.md"])
            self.assertEqual(ci_plan.plan_for_event(root, "pull_request", base, head), expected(docs=True))

            changes = [
                original.replace("stdout=hello", "stdout=changed"),
                original.replace('println("hello")', 'println("changed")'),
                original.replace("<!-- /check-docs -->", ""),
                original.replace("<!-- check-docs: stdout=hello -->", ""),
                original + "\n" + region,
                original.replace("```carrot", "```text"),
                original.replace('fn main() { println("hello") }', ""),
                original.replace("carrot build", "carrot build --release"),
                original.replace("docs/releasing.md", "release policy"),
                original + "\n```sh\nunclosed fence\n",
                original.replace(region, "```md\n" + region + "```\n"),
            ]
            for i, changed in enumerate(changes):
                with self.subTest(case=i):
                    head = commit(changed)
                    self.assertEqual(ci_plan.changed_paths(root, base, head), ["README.md"])
                    self.assertEqual(ci_plan.plan_for_event(root, "pull_request", base, head), expected(True, True))
            # A renamed README loses the checked contract even when its byte content is unchanged.
            head = commit(original)
            (root / "docs").mkdir()
            git("mv", "README.md", "docs/old-readme.md")
            git("commit", "-qm", "rename README")
            renamed = git("rev-parse", "HEAD")
            self.assertEqual(set(ci_plan.changed_paths(root, base, renamed)), {"README.md", "docs/old-readme.md"})
            self.assertEqual(ci_plan.plan_for_event(root, "pull_request", base, renamed), expected(True, True))
            git("rm", "docs/old-readme.md")
            git("commit", "-qm", "delete renamed README")
            deleted = git("rev-parse", "HEAD")
            self.assertEqual(ci_plan.plan_for_event(root, "pull_request", base, deleted), expected(True, True))

    def test_git_diff_includes_rename_deletion_and_all_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def git(*args):
                return ci_plan.git(root, *args).decode().strip()

            def write(path, text):
                file = root / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text, encoding="utf-8")

            git("init", "-q")
            git("config", "user.name", "CI plan fixture")
            git("config", "user.email", "fixture@example.invalid")
            git("config", "commit.gpgsign", "false")
            write("crates/foo.rs", "fn main() {}\n")
            write("docs/old.md", "old")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            # The target branch progresses on an unrelated path; it is not part
            # of the proposed change and must not spoil a docs-only PR.
            git("checkout", "-qb", "base-advanced")
            write("std/base.ct", "base changes")
            git("add", ".")
            git("commit", "-qm", "advance base")
            advanced = git("rev-parse", "HEAD")
            git("checkout", "-qb", "pr", base)
            git("mv", "docs/old.md", "docs/new name.md")
            git("commit", "-qm", "docs rename")
            head = git("rev-parse", "HEAD")
            self.assertEqual(set(ci_plan.changed_paths(root, advanced, head)), {"docs/old.md", "docs/new name.md"})
            self.assertEqual(ci_plan.plan_for_event(root, "pull_request", advanced, head), expected(docs=True))
            # Rename a code file into a prose path: the old code path must be
            # included. Add >300 files before the website entry alphabetically.
            git("mv", "crates/foo.rs", "docs/former-code.md")
            for i in range(305):
                write(f"docs/aa-{i:03}.md", "new")
            write("website/zz-last.md", "site")
            git("add", ".")
            git("commit", "-qm", "mixed")
            head = git("rev-parse", "HEAD")
            paths = ci_plan.changed_paths(root, advanced, head)
            self.assertIn("crates/foo.rs", paths)
            self.assertIn("website/zz-last.md", paths)
            self.assertGreater(len(paths), 300)
            self.assertEqual(ci_plan.plan_for_event(root, "pull_request", advanced, head), expected(True, True, True))


class ResultTests(unittest.TestCase):
    def env(self, code, docs, fuzz, public):
        truth = lambda value: str(value).lower()
        status = lambda needed: "success" if needed else "skipped"
        return {
            "CHANGES_RESULT": "success", "CODE_NEEDED": truth(code), "DOCS_NEEDED": truth(docs),
            "FUZZ_NEEDED": truth(fuzz), "PUBLIC_REPO": truth(public), "DOCS_RESULT": status(docs),
            "LINUX_RESULT": status(code), "ARM_RESULT": status(code and public), "MACOS_RESULT": status(code),
            "WINDOWS_RESULT": status(code), "FUZZ_RESULT": status(fuzz),
        }

    def test_ci_ok_only_passes_correct_terminal_states(self):
        # Every combination, including the public-only native ARM runner.
        for bits in range(16):
            code, docs, fuzz, public = (bool(bits & (1 << bit)) for bit in range(4))
            env = self.env(code, docs, fuzz, public)
            self.assertEqual(ci_plan.verify_results(env, "ci"), [])
            for key, value in env.items():
                if key.endswith("_RESULT"):
                    for bad in ("failure", "cancelled", "", "skipped" if value == "success" else "success"):
                        with self.subTest(bits=bits, key=key, bad=bad):
                            self.assertTrue(ci_plan.verify_results({**env, key: bad}, "ci"))
                else:
                    self.assertTrue(ci_plan.verify_results({**env, key: ""}, "ci"))

    def test_website_ok_checks_build_and_planner(self):
        for needed, result in (("true", "success"), ("false", "skipped")):
            env = {
                "CHANGES_RESULT": "success", "WEBSITE_NEEDED": needed, "BUILD_RESULT": result,
                "PUBLISH_NEEDED": "false", "DEPLOY_RESULT": "skipped",
            }
            self.assertEqual(ci_plan.verify_results(env, "website"), [])
            for key in env:
                self.assertTrue(ci_plan.verify_results({**env, key: "failure"}, "website"))
            self.assertTrue(ci_plan.verify_results({**env, "BUILD_RESULT": "cancelled"}, "website"))
        main = {"CHANGES_RESULT": "success", "WEBSITE_NEEDED": "true", "BUILD_RESULT": "success", "PUBLISH_NEEDED": "true", "DEPLOY_RESULT": "success"}
        self.assertEqual(ci_plan.verify_results(main, "website"), [])
        self.assertTrue(ci_plan.verify_results({**main, "DEPLOY_RESULT": "failure"}, "website"))


class DocsTests(unittest.TestCase):
    def test_static_docs_checks_links_and_anchors_even_after_target_removal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            ci_plan.git(root, "init", "-q")
            (root / "LICENSE").write_text("MIT", encoding="utf-8")
            (root / "A.md").write_text("[link](B.md#a-heading)\n\n```\n[example](missing.md)\n```\n", encoding="utf-8")
            (root / "B.md").write_text("# A heading\n", encoding="utf-8")
            (root / "README.md").write_text('<a href="#home">start</a>\n# Home\n![image](logo.png)\n<img src="logo.png">\n', encoding="utf-8")
            (root / "logo.png").write_bytes(b"fixture")
            (root / "website").mkdir()
            (root / "website" / "index.md").write_text("[site link](/api/)\n", encoding="utf-8")
            ci_plan.git(root, "add", ".")
            self.assertEqual(ci_plan.static_docs(root), [])
            (root / "README.md").write_text('<a href="#missing">start</a>\n# Home\n<img src="no.png">\n', encoding="utf-8")
            problems = ci_plan.static_docs(root)
            self.assertTrue(any("README.md" in problem and "no heading matches" in problem for problem in problems))
            self.assertTrue(any("README.md" in problem and "broken link" in problem for problem in problems))
            (root / "B.md").write_text("# Different\n", encoding="utf-8")
            self.assertTrue(any("no heading matches" in problem for problem in ci_plan.static_docs(root)))
            ci_plan.git(root, "rm", "-f", "B.md")
            self.assertTrue(any("broken link" in problem for problem in ci_plan.static_docs(root)))


if __name__ == "__main__":
    unittest.main()
