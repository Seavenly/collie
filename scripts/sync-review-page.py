"""Import the portable parts of review-flow. Pass the config/claude directory."""
from pathlib import Path
import subprocess
import sys

source = Path(sys.argv[1]).resolve()
dest = Path(__file__).resolve().parents[1] / "server/src/workflows/review/page"
dest.mkdir(exist_ok=True)
rev = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
js = (source / "scripts/render-overview.js").read_text()


def between(start, end):
    return js[js.index(start):js.index(end, js.index(start))].rstrip()


# Node's CLI, filesystem, subprocesses and checkout access stay outside the VM.
parts = [
    f"// Generated from review-flow {rev} by scripts/sync-review-page.py.",
    between("const LEVELS =", "function main("),
    between("function isObj(", "function readText("),
    between("function lint(", "const LEDGER_STATUS"),
    between("function levelFor(", "  const show = spawnSync(") + "\n}",
    between("function oldSideRev(", "function pageCheckView("),
    between("function correctionNote(", "// A ref into a file"),
    between("function refHtml(", "function renderFallback("),
    between("function wrap(", "if (require.main").replace('  const shell = fs.readFileSync(SHELL, "utf8");\n', ""),
]
# Parameterize only fixed attribution. Never rewrite text in the finished
# page, which can contain verbatim findings or quotations from the PR.
portable = "\n\n".join(parts)
for original, native in [
    ("Built from the review's comments.json by render-review.js.", "Built from the saved Trails review."),
    ("Built by render-overview.js", "Built by Collie"),
    ("Codex cross-check:", "Independent cross-check:"),
    ("Page check (Codex)", "Page check"),
    ("Page check note (Codex)", "Page check note"),
    ("Codex page check", "page check"),
]:
    # The original uses template strings except for the disabled audit label.
    portable = portable.replace('"Codex cross-check: off"', '`Codex cross-check: off`')
    assert original in portable
    portable = portable.replace(original, '${nativePage ? "' + native + '" : "' + original + '"}')
(dest / "overview.js").write_text(portable + "\nlet nativePage = false;\n")
kit = source / "scripts/pr-overview"
(dest / "shell.html").write_bytes((kit / "shell.html").read_bytes())
explainer = (source / "agents/explainer.md").read_text()
reference = (kit / "REFERENCE.md").read_text()
(dest / "explainer.md").write_text(
    explainer[explainer.index("## The reader"):explainer.index("## The file")].strip()
    + "\n\n" + reference[reference.index("## The fields"):].strip() + "\n"
)
